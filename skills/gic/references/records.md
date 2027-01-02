# Git Console records (schema 1)

Field names only grow. Times are UTC milliseconds (`*_ms`). Host text is
cleaned of control, bidi and invisible characters and listed in
`meta.untrusted_fields`. A name there matches a field at any depth: a
row field, a field inside a row's lists or objects (`next`'s `blockers`
in `reasons[]`), or a field of `meta` (`next`'s
`meta.sources[].waiting_error`). `"unknown"` always means Git Console does not
know; what `null` means is given for each field below (and in `gic
schema`): for example `approvals_required: null` is no rule, while
`approvals: null` is not known. Every row has `trust` (`integrity`: `trusted`
or `untrusted`; `confidentiality`: `public`, `private` or `unknown`), and
`meta.trust` is the strictest of them (`docs/specs/cli.md`, "Trust
labels"). `gic schema` prints the same as JSON Schema,
from the types that build the records; this page explains the values.

A row with a title or a text names its author and `author_association`:
the author's tie to the repo as GitHub gives it (`OWNER`, `MEMBER`,
`COLLABORATOR`, `CONTRIBUTOR`, `NONE`, …), or `null` when it is not known.
A landed commit, a search commit and a `branch` row of `gic ci` have it
for their PR (`pr_author_association`), as has the `meta` of a command
about one PR (`pr threads`, `xray pr`, `ci <PR>`, `ci failures`). A triage row
has `reporter_association`.

## `gic activity`

| Record | Fields |
|---|---|
| `meta` | `schema`, `command`, `account`, `read_at_ms`, `repos` (repos with an event sync), `failing_repos`, `unsynced_repos` (repos of my world that never synced, as in `landed`), `synced_at_ms` (the stalest repo's last sync; `null` if one never synced), `complete_since_ms` (the history is complete from here on), `repo_in_world` (with `--repo`: whether the repo is in my world, which holds `[changes] repos` also before their first sync; `false`: Git Console has no data for it; `null` without `--repo`), `repo_not_found_at_ms` (with `--repo` of a `[changes] repos` entry: when GitHub did not find it, or this token cannot see it, in the last sync that looked; Git Console has no data for it; `null` otherwise), `repo_status` (with `--repo`: `read`, `queued` (in `[changes] repos`, not read yet), `not_found` or `not_read` (not in my world); only `read` means 0 rows say "nothing happened"; `null` without `--repo`), `repo_hint` (when `repo_status` is not `read`: what to do, such as how to add the repo to `[changes] repos`; the repo's new name when you asked by an old one; `null` otherwise), `filter` (the `--filter` line: only the events that pass it are printed; `null` without it), `untrusted_fields` |
| `event` | `id` (stable, `activity:<n>`; `activity:merge-<repo>-<commit>` for a merge that GitHub sent no event for, told from its PR), `seq` (insertion order), `repo`, `kind` (`push`, `force_push`, `pr_merge`, `merge_queue_merge`, `branch_creation`, `branch_deletion`), `ref`, `before`, `after`, `actor`, `actor_kind` (`user`, `bot`, or `unknown`: as GitHub types the actor's account; `unknown` for an event stored before Git Console read it), `at` (host time, verbatim: display only), `at_ms`, `pr` (its PR: a landing's; for a push to a branch, first the PR from the pushed branch that holds `after`, as the events sync read it, else the one cached PR whose head or commits hold `after`; else the PR of its branch: only a `push` or `force_push` to a branch that no commit links; never a landing (an event the landed sync mapped, in any state), the repo's default branch, or a branch of a repo whose default branch is not known; only a cached PR of the same repo whose head branch is in that repo and has that exact name; only a PR open on the branch at the push: opened at or before it, and open when read at or after the push, or merged or closed at or after it; only when exactly one PR fits and no other may (an open PR read before the push, or a merged or closed PR updated at or after the push whose end time is not known); else `null`: none known, or not read yet), `commits` (commits a landing put on its default branch; `null` otherwise) |
| `end` | `count` (the rows printed), `more` (more rows match, with `--filter` more that pass it: call again), `next` (the cursor for `--after`; with the same `--filter`, the pages hold each row that passes once) |

## `gic pr status <PR>`

One PR: `meta`, one `pr_status` record, `end`. `--sync` reads the PR's
detail from GitHub first, and again after 5 s (at most 3 times) while
GitHub has not computed the merge state; without `--sync`, a PR with no
stored detail is `not_found` (exit 4).

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"pr status"`), `account`, `read_at_ms`, `synced_at_ms` (when the detail was read), `untrusted_fields` |
| `pr_status` | `id`, `repo`, `number`, `state` (`open`, `closed`, `merged`), `draft`, `head`, `verdict` (`ready`, `blocked`, `in_merge_queue`, `unknown`: GitHub has not computed it, `not_read`: no detail for this head, `merged`, `closed`), `summary` (the words the TUI shows), `blockers` (see below), `merge_state` and `mergeable` (GitHub's values verbatim, or `"unknown"`; `mergeable` is `MERGEABLE`, `CONFLICTING`, or `UNKNOWN` while GitHub still checks, from the newest list or detail read for `head`), `size` (`{additions, deletions, changed_files}` for `head`, or `"unknown"`), `areas` (where the PR changes, from its file list for `head`: `{areas: [{kind, path, files}], listed, total, complete, read_at_ms}`; `kind` is `dir` with `path` the folder two levels deep, or `tests`, `docs`, `generated`, `ci` with `path: null`; `complete: false` means only the first `listed` of `total` files count; or `"unknown"`), `queue` (`{position, state, eta_secs}`, `null`, or `"unknown"`), `required_checks` (names, or `"unknown"`), `approvals_required` (a number, `null` for no rule, or `"unknown"`; for a layer of a native stack above its base, both are the stack base's: GitHub applies them to every layer), `review` (GitHub's decision: `approved`, `changes_requested`, `review_required`; `none`: GitHub gives none and the base's rules ask for no approval; `unknown`: not read, or GitHub gives none while the rules may ask for an approval), `approvals` and `changes_requested` (reviewers whose latest opinion is an approval or a change request; `null`: not known; read them when `review` is `unknown`), `approvals_by_people`, `approvals_by_bots`, `changes_requested_by_people`, `changes_requested_by_bots` (those split by the type GitHub gives each reviewer's account; `null`: a type not known; `review` stays GitHub's decision, which can rest on a bot's approval alone, such as Copilot code review's), `pending_review` (your own review that is not sent yet: GitHub shows a pending review to its writer alone; `{comments, started_at_ms, updated_at_ms}`, GitHub's count and times; `null`: none; `"unknown"`: not read; Git Console never sends it), `auto_merge` (`{enabled_at_ms}` when auto-merge is on, `null` off, `"unknown"` not read for `head` or an on read more than an hour ago, never "off"; from the newest list or detail read of `head`), `auto_merge_at_ms` (when that read started; `null`: not read), `auto_merge_unknown` (why `auto_merge` is `"unknown"`: `not_read`, or `old_read`: on, read more than an hour ago, and the author can turn it off with no push; `null` when known), `ci` (`success`, `failure`, `pending`, `error`, `expected`, `none`, `unknown`), `ci_unknown` (why `ci` is `"unknown"`: `not_checked`: GitHub's rollup says passing or no checks, and Git Console did not check the head for workflows that wait for approval yet, so run `pr status --sync`; `not_counted`; `may_have_expired`; `not_read`; else `null`), `ci_at_ms` (when Git Console last saw this `ci` state from GitHub; it can be much older than the row's other times, because GitHub deletes old CI history and Git Console then keeps the state it saw for that head; it has a time also while `ci` is `"unknown"`: that of the rollup the check waits for; `null`: no CI state read. Use this as the age of `ci`), `ci_runs` (with `ci` `pending`, `running` when a check run of the head is `IN_PROGRESS`, `waiting` when each check that has not finished is a run that waits to start, from checks read for the head no earlier than `ci_at_ms`, as in `gic ci`'s `pr` records; `null`: they do not say, so Git Console does not know whether the checks run or wait, or `ci` is not `pending`), `checked_at_ms`, `checks_end` (only while a check runs: the running check that usually ends last, `{name, workflow, time_left}` with `time_left` as in `gic ci <PR>`; `"unknown"` with `checks_end_unknown`: `not_read`, `older_head`, `list_cut`, `waiting_for_approval`, or a running check's `time_left_unknown`; host text: `name`, `workflow`), `release_rhythm` (only while `standing.stage` is `unreleased`: how often the repo starts a new line of stable releases (when every stable name is semver, a release is in the line of its `major.minor`; else every release is in the line of its branch point), `{p50_ms, p25_ms, p75_ms, gaps, prereleases, moving, off_main, patches, unknown_lines, same_hour, last_tag, last_at_ms, since_last_ms, from_ms, to_ms, source, rule}`; gaps between line starts, by the publish times of stored GitHub Releases from `from_ms` (from there the list was read whole) to `to_ms` (the read); prereleases, moving tags, later releases of a line (`patches`), lines that may have started before `from_ms` (`unknown_lines`) left out and counted apart (`off_main`: always 0 now), from 4 gaps (5 line starts); `since_last_ms` is as of the read, never now; `"unknown"` with `release_rhythm_unknown`: `not_read`, `tags_only`, `unplaced`, `unknown_line_inside` (a semver line that started inside the window at a time not known), `too_few`, `uneven`, `mixed_repos`; left out at other stages and for a repo with no releases; host text: `last_tag`), `unreleased` (only while no release holds the merged PR: what waits to ship on the default branch, the PR's commits among it, as in a `landed` `branch` record; host text: `since_tag`) and `unreleased_unknown` (that record's `unknown_reason`, or `quiet`: nothing landed in 30 days; `null` when known), `standing` (where it stands, as the TUI's Path: `stage`, `track` (`on`, `off`, `unknown`), `why`, `since_ms` (with `off`: since when the off fact holds, or `null`), `as_of_ms`, `old_ms`, `ci` (`passed`, `failed`, `no_checks`, `not_known`), `ci_unknown` (why `ci` is `not_known`: `cancelled`, `not_settled`, `expired`, `not_read`; `null` when known; left out before the merge), `release` (the first stable release, a tag name: host text; in a repo that has only ever published prereleases, its first prerelease), `prerelease` (`{tag, at_ms, only_prereleases}`, the first prerelease that holds it before any stable one, or `null`; stage `prereleased`: a prerelease holds it and no stable release does yet, so it is on the way, not arrived; with `only_prereleases` (the repo has only ever published prereleases) the stage is `released` instead, with that tag as `release`: released, marked (pre); in older builds it was `prereleased`; host text: `tag`); `review_wait_usual` (only while the PR waits for review: `stage` `review`, neither approved nor sent back): how long the repo's merged PRs waited for a first review by a person who is not the author, `{p25_ms, p50_ms, p75_ms, prs, merged, no_person_review, reviewed_as_draft, cut, from_ms, to_ms, source, rule}`, from the newest 100 merged into the base in 30 days, from 40 waits, no 90th percentile; only merged PRs, so it promises nothing about this PR; no reviewer names; `"unknown"` with `review_wait_usual_unknown`: `not_read`, `not_whole` (the last read failed or was partial), `too_few`; with `track: unknown` the stage is not an answer of its own: `unreleased` with `why: release_not_known` means the release is not known; see `docs/specs/follow.md`), `journey` (see below), `drift` (see below), `drift_error` (why `drift` is `"unknown"` when its last read failed: `rate_limited`, `auth`, `network`, `host`, `not_found`; `null`: not read yet or `drift` known), `checked_on_head` (what the host says was checked on `head`: `reviews` (each reviewer's `state`, `kind`, `on`: `head`, `older` with `commit`, `commits_since`, `commit_in_pr`, `no_commit` or `unknown`, and `write_access`; `head_approvals_by_people` and `head_approvals_by_bots` count accounts with write access, `head_approvals_without_write` the others; `cut`; the first 5 reviewers, `reviewers_total` counts all), `required_checks` (`required` (a count), `never_reported`, `passed_after_failing` (an earlier run of the same check failed), `run_ran_again` (only its run ran again: never "it failed first"), first 10 each with totals), `tests` (`test_files`, `files`), `owners` (from stored CODEOWNERS, first 5, `owners_total`, `read_at_ms`), `base` (from `drift`); each part `"unknown"` with its `_unknown` reason, never a guess; no score; see `docs/specs/cli.md`) |
| `journey` | `read_at_ms` (the detail read; `null`: none) and one object per stage, in order: `opened`, `ready`, `first_review`, `approved`, `queued`, `merged`, `ci_on_base`, `release`. Each: `state` (`done`; `none`: did not happen, or not yet; `unknown`; `not_on_default_branch`; `no_releases`; `reverted`, `release` only), `at_ms`, `wait_ms` and `wait_from` (the wait since the nearest earlier stage, in this order, with a time no later than its own; `null` without one), `unknown_reason` (`not_read`: no detail read holds it; `cut`: GitHub holds more than Git Console read; `no_time`; `not_synced`: the repo's default branch is not synced; `not_landed`: the landed store, 30 days of your repos, does not hold the commit: for `release`, run it with `--sync`, which asks GitHub for the first release of an older PR; `landed_unknown`; `release` only: `revert_not_known`, `revert_reverted`, `revert_undone_not_known`, `revert_release_not_known`). `ready`: the first "ready for review" of a PR opened as a draft, and `drafts` (`{opened_as_draft, back_to_draft, draft_ms, draft_now}` or `"unknown"`). `first_review`, `approved`: a person's who is not the author, and `bot_at_ms` (a bot's that came first); an approval a later push dismissed still counts. `approved` `none` is no GitHub approval, never "not approved": some repos approve by labels or commands. `queued`: the last entry to the merge queue, `entries`, `first_at_ms` (the first entry; `null`: never), `in_queue_ms` (time in the queue over every entry), `removals` (`[{at_ms, reason}]`; a merge by the queue is not a removal). `merged`: `by`, `by_kind` (`user`, `bot`, `unknown`; `null` when not merged). `ci_on_base`: `ci` as in `landed`; `at_ms` and `wait_ms` are of the last GitHub Actions push run (`source: "actions"`), never the end of all CI; `time_unknown`: why `done` has no time, as `ci_took_unknown`. `release`: done at the first stable release (as `standing`; in a repo that has only ever published prereleases, at its first prerelease), `tag`, `prerelease` (`true` only in that case), `first_prerelease` (`{tag, at_ms, only_prereleases}`: the first prerelease that holds it before any stable one, a stop on the way; with `none` it waits for a stable release; `null`: none, not known, or a repo of prereleases only, where `tag` is the prerelease; the stage follows the rule of an issue's `ship`), `reverted_by` (`{oid, pr}`: the commit that reverts it; with `done`, it landed after the release; `null`: none stored, or not known), `reverted_by_unknown` (`true`: Git Console cannot tell whether a commit reverts it; then `reverted_by` is `null`); `at_ms` `null` for a tag; its wait counts from `merged` (lead time), not from CI's end. Host text: `merged.by`, `queued.removals[].reason`, `release.tag` |
| `drift` | What landed on the PR's base branch since its merge base (an open PR), or `"unknown"` until `--sync` reads it for its head and base. `base`, `base_tip`, `merge_base`, `merge_base_at_ms`, `commits` and `commits_kind` (`first_parent`: the base's own commits; `all`: GitHub's count, merged branches' commits too), `commits_without_pr` (`null`: not known), `prs` (PRs merged into the default branch since the merge base; `null` with `prs_unknown_reason`: `not_default_branch` for a stacked PR, `older_than_window` past 30 days, `not_checked` while not all are read), `checked_prs` (read with their files), `complete`, `prs_touching` and `may_touch_total` (how many touch, and may touch; `null`: the PR's own files not read), `touching` and `may_touch` (`owner/repo#n`; may touch: a file list is cut; at most 20 each, newest first), `read_at_ms`, `error` (a later compare failed; the fields are from the read before), `prs_error` (a later read of the merged PRs failed; the commits are fresh). Only `gic pr status --sync` reads it, again after 10 minutes or when the PRs were not all read; under a rate limit it says `rate_limited`. Host text: `base` |
| `blockers[]` | `code`, in the order to act on them: `layer_below` (a layer below in the PR's native stack that is not ready, base first, with `position`, `number` and `why`: `draft`, `conflicts`, `checks_failing`, `changes_requested`, `review_required` or `checks_pending`), `draft`, `conflicts`, `behind_base`, `required_checks_failing`, `required_checks_missing` (not reported yet), `workflows_waiting_approval` (`count`), `required_checks_pending`, `changes_requested`, `review_required` (`approvals_required`), `threads_unresolved` (`count`; only when the rules require resolving threads), `unexplained` (GitHub says blocked and nothing Git Console reads says why: a rule Git Console cannot read, such as branch protection, which GitHub hides from non-members, or a ruleset setting the API does not give; or a new run of a required check's workflow on the same head that has not reported the check yet). The check codes carry `checks`; a check GitHub itself marks required (`isRequired`) counts even when `required_checks` does not name it. |
| `end` | `count` (1), `more` (false), `next` (`null`) |

## `gic pr show <PR>`

One PR's body, reviews and conversation from the stored detail (`--sync`
reads it from GitHub first; without one: `not_found`, exit 4): `meta`,
`pr`, `body`, each `review`, each `comment`, `end`. The body comes
first, then reviews, then the newest comments while their text fits
`--max-bytes` (32 KB, at least 8 KB: the budget covers the bodies'
text); comments print oldest first. Hidden text (HTML comments,
`<details>`, `[//]: # (…)` comments) is left out of every body and
counted; `--include-hidden` keeps it.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"pr show"`), `account`, `read_at_ms`, `pr`, `pr_id`, `synced_at_ms`, `reviews_total` and `comments_total` (GitHub's counts, or `"unknown"`: a detail stored before Git Console asked), `comments_stored` (GitHub's last 50), `pending_review` (as in `pr status`), `max_bytes`, `include_hidden`, `untrusted_fields`, `trust` |
| `pr` | `id`, `repo`, `number`, `title`, `author`, `author_association` (as GitHub gives it: `OWNER`, `MEMBER`, `COLLABORATOR`, `CONTRIBUTOR`, `NONE`, …; `null`: not known), `author_kind` (the account's type as GitHub gives it: `user`, also a deleted account, which GitHub gives as `ghost`; `bot`, an app such as Copilot or Dependabot; `unknown`: no account given, or a type Git Console does not know; never read from the login), `state`, `draft`, `base` and `head_ref` (`null`: not known; `head_ref` is also `null` for a fork's branch), `head`, `labels`, `labels_whole` (`false`: GitHub's answer gave only some of the labels; one that is not in `labels` is not known, never missing), `created_at_ms`, `updated_at_ms`, `trust` |
| `body` | `text` (cleaned, at most 8 KB), `truncated`, `bytes_total`, `hidden_markup` (text a reader of the page does not see, such as HTML comments, `<details>`, `[//]: #` comments, unused footnotes and attributes), `hidden_left_out` (hidden blocks left out of `text`; 0 with `--include-hidden`), `code_hidden_chars` (hidden characters cleaning took out of its code blocks, ```suggestion blocks too, counted as `thread.hidden_chars`; also in a part the cut drops), `trust` |
| `review` | each writer's latest approval or change request (GitHub's `latestOpinionatedReviews`; reviews that only comment keep no text): `author`, `author_association`, `author_kind`, `state` (verbatim), `submitted_at_ms`, `body` (at most 4 KB; `""`: no text), `body_truncated`, `hidden_markup`, `hidden_left_out`, `code_hidden_chars` (as in `body`), `trust` |
| `comment` | a conversation comment, not on a line: `id`, `author`, `author_association`, `author_kind`, `created_at_ms`, `minimized` and `minimized_reason` (GitHub hid it; the text stays), `body` (at most 4 KB), `body_truncated`, `hidden_markup`, `hidden_left_out`, `code_hidden_chars` (as in `body`), `trust` |
| `end` | `count`, `bytes` (text printed), `reviews_left_out` and `comments_left_out` (the budget left them out), `hidden_left_out` (hidden blocks left out of all bodies), `truncated` (something was cut or left out), `more` (false), `next` (`null`) |

## `gic pr list [--mine | --needs-review | --section TITLE]`

A section's rows from the cache, newest update first: `--mine` (my open
PRs) and `--needs-review` are `gic next`'s searches; `--section` a saved
section; without one, the config's first section. `--sync` reads that
search from GitHub first. `--head-prefix P` keeps PRs whose head branch
starts with `P`; `--limit N` the first N; `--fields` some row fields.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"pr list"`), `account`, `read_at_ms`, `list` (`section`, `mine`, `needs_review`), `section` (its title), `synced_at_ms` (`null`: never synced), `complete`, `error`, `total`, `hidden` (as in `next`'s `sources`), `rows` (rows the cache holds), `head_prefix`, `head_unknown` (with `--head-prefix`: rows whose branch Git Console does not know, such as a fork's; left out, they may match), `untrusted_fields`, `trust` |
| `pr` | `id`, `repo`, `number`, `title`, `author`, `author_association`, `author_kind`, `state`, `draft`, `base`, `head_ref`, `head`, `head_at_ms` (the date GitHub gives the head commit, its committer date: a host time, not a push time; Git Console calls no PR stale: compare it with `meta.read_at_ms`), `ci`, `ci_unknown`, `ci_at_ms`, `ci_runs` and `review` (as in `pr status`; with no decision from GitHub, `review` is `"unknown"` and `approvals`, `changes_requested` say what reviewers said), `approvals`, `changes_requested`, `approvals_by_people`, `approvals_by_bots`, `changes_requested_by_people`, `changes_requested_by_bots` (as in `pr status`), `mergeable`, `size`, `areas` (as in `next`), `read_by_viewer`, `updated_at_ms`, `read_at_ms`, `not_seen_since_ms` (the section's last sync did not list it: it may have left; `null`: it did), `facts_read_at_ms` (when its CI and review were read), `trust` |
| `end` | `count`, `more` (true: `--limit` cut the list), `next` (`null`) |

## `gic agent-context <PR>`

One bounded document about a PR, from the cache; `--sync` reads the PR,
its CI failures, its commits and its first 100 changed files first. `--format md` (the default)
prints Markdown; `--format json`, `--json` or `--ndjson` print these
records. The whole document fits `--max-bytes` (32 KB, at least 8 KB).

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"agent-context"`), `account`, `read_at_ms`, `pr`, `pr_id`, `synced_at_ms` (when the detail was read), `max_bytes`, `trusted_only`, `include_hidden`, `untrusted_fields`, `trust` |
| `summary` | `repo`, `number`, `title`, `author`, `author_association`, `author_kind` (as in `pr show`), `state`, `draft`, `verdict`, `ci`, `review` (as in `pr status`), `unresolved_threads` (`"unknown"` also when GitHub has more threads than the cache's 100) and `unresolved_threads_at_least` (among the ones held), `failed_checks` (`"unknown"` without `--sync`, or when not every check was listed) and `failed_checks_at_least` (`null`: not read), `versions` (`"unknown"`: commits or versions not read, or read for an older head), `reviewed_by_me`, `new_since_my_review` (`false` also when I never reviewed), `sections` (each section's state, also the ones left out), `trust` |
| `next` | `command` (built from the stable ID, never from host text), `why` (`sync`, `files`, `more_threads`, `filtered`, `ci_failures`, `commits`, `body`, `left_out`) |
| `section` | starts a section; the records up to the next `section` are its own: `name` (`status`, `threads`, `ci_failures`, `commits`, `areas`, `overlap`), `state` (`complete`; `cut`: `listed` of `total`, `total: null` when not known; `filtered`: `--trusted-only` left comments out; `stale`: commits read for an older head or base; `partial`: commits stored before Git Console read versions; `unknown`; `not_read`; `left_out`: it did not fit, `bytes` says what it needs and the summary names it), `listed`, `total`, `read_at_ms` (`null`: not known), `bytes`, `why` (`no_commits`, `not_synced`, `no_files`, `not_open`, `old_head`, `no_versions`, `trusted_only`, `others_not_known`, `cut_list`) |
| `status` | the `pr_status` record of `gic pr status` |
| `thread` | a `thread` record of `gic pr threads`, unresolved threads only; without `--include-hidden`, comment bodies leave out HTML comments and `<details>` (`hidden_markup` stays true); with `--trusted-only`, only comments by `OWNER`, `MEMBER` and `COLLABORATOR` (it drops bots, apps and the PR author's replies when GitHub ties the author as `NONE`), and `comments_filtered` counts the comments it left out |
| `annotation`, `job` | the records of `gic ci failures` (only after `--sync`) |
| `commits` | `listed`, `total`, `complete`, `current` (the list is for the head now), `read_at_ms` (`null`: not known), `open_threads`, `push_boundaries`, `force_pushes`, `versions_total` (`null`: versions not read), `versions` (the newest 10: `number`, `how`, `head`, `pushed_at_ms`, `commits`, `ci`, `my_review`, `new_since_my_review`), `trust` |
| `areas` | `areas` (as in `pr status`), `trust` |
| `overlap` | `base`, `prs` (at most 10: `id`, `number`, `title`, `paths` (at most 10), `paths_total`), `prs_total`, `compared`, `not_known`, `complete` (this PR's file list is whole), `trust` |
| `end` | `count`, `bytes` (the document in this form), `truncated` (a section is cut or left out), `left_out` (section names), `hidden_left_out` (hidden blocks left out of comments), `untrusted_left_out` (comments `--trusted-only` left out) and `unknown_association_left_out` (left out because their author's tie is not known), `more` (false), `next` (`null`) |

In Markdown the headings, states, counts, IDs and next commands are
Git Console's own words; host text (titles, names, paths, bodies, logs) sits
only inside blocks fenced with `untrusted-<word>` and followed by the
line `untrusted-<word> ends`, where the word is new in each run (drawn
again when a text holds it) and the fence is longer than any run of
backticks in the text.

## `gic landed`

| Record | Fields |
|---|---|
| `meta` | `schema`, `command`, `account`, `read_at_ms`, `since_ms`, `repos`, `failing_repos`, `releases_failing_repos`, `unsynced_repos`, `synced_at_ms`, `complete_since_ms`, `landings_pending`, `landings_unreached`, `landings_gone`, `landings`, `landings_failed`, `landings_reverted`, `ci_took_count`, `ci_took_median_ms`, `ci_took_p90_ms` (GitHub Actions push runs, green at the first attempt; the two times `null` in a window of several repos), `ci_took` (the same per repo, with `from_ms`, where its times start: later than the window's start when the stored runs do not reach back to it, so it is then not the window's median; and `excluded` by reason), `new_count` (landings in the window that Git Console mapped after the user last looked in the TUI's Landed), `looked_at_ms` (the oldest such look among the repos in scope; `null`: none, so nothing is new), `red_streaks` (see below), `red_ms` (how long the default branches were red in the window: per repo the time at least one check was red, summed over the repos; `null`: a streak's time is not known, or a landing the stored runs do not reach may hide one), `repo_in_world`, `repo_not_found_at_ms`, `repo_status` and `repo_hint` (as in `activity`), `filter` (the `--filter` line: only the landings that pass it are printed; the other `meta` fields and the `branch` records describe the whole window; `null` without it), `untrusted_fields` |
| `red_streaks[]` | in `meta`, each red streak of a check that reaches into the window, per check newest first: `repo`, `workflow` (host text), `from_oid` (first red landing), `to_oid` (`null`: still red, or not known), `red_since_ms` (`null`: the stored runs do not reach a pass before it), `green_at_ms`, `how` (`commit`, `retry`: a re-run that passed ends a streak too; `null` while not ended), `still_red`, `stale` (an Actions workflow red, with no run for 7 days while newer landings were read: it stopped running on push; not known now, never green), `not_named` (a newer read rollup does not name the check: not known now, never green), `before_window`, `red_ms` (time in the window; `null`: not known), `red_landings`. A commit with no run of the workflow, or only a cancelled run, is skipped, never green |
| `landed` | `repo`, `oid`, `headline`, `author`, `landed_at_ms`, `kind`, `actor`, `position` (0: the tip the push or merge put there), `pr` (number, also of a PR that the project landed by a push and then closed, so that PR reads `closed`, not `merged`; `"direct"`; or `"unknown"`, such as a commit that names a PR which GitHub does not tie to it), `ci` (`pass`, `fail`, `running`, `waiting`, `pending`, `cancelled`, `no_runs`, `unknown`; counts every check and commit status, as GitHub's rollup does; `running`: a workflow's newest run is in progress, `waiting`: none is and one waits to start, `pending`: not finished and Git Console does not know which of the two; also runs that wait beside a pending rollup, which can hold another app's check that runs; a cancelled check of any workflow or app is no failure (founder, 2026-11-30): `cancelled` when only cancelled checks fail GitHub's rollup, where `fail` was given before; `unknown`, also where `fail` was given before, when neither the stored check list nor GitHub's count of the checks can tell a cancelled check from a failed one; only a check that failed gives `fail`; `fail` with `failed` and `failed_checks` empty: a check failed, its name is not read yet), `failed` (red workflow names), `cancelled` (with `ci` `cancelled`: the cancelled workflows, then the cancelled checks of other apps), `failed_checks` (`[{name, failed}]`: other apps' checks, commit statuses and Actions workflows of other events that failed, such as `buildkite/bun`; `[]` while not read; host text; a check that was only cancelled is not in it), `release` (`{tag, prerelease}`, `"unreleased"`, `"no_releases"` or `"unknown"`; the release that holds the commit, also after a revert), `ship` (whether its change shipped: `released`, `unreleased`, `no_releases`, `reverted` or `unknown`) and `ship_unknown` (`not_placed`, `revert_not_known`, `revert_reverted`, `revert_undone_not_known`, `revert_release_not_known`; else `null`; `released` with a `reverted_by`: a later commit reverts it, the release holds it all the same), `ship_prerelease` (with `ship` `released`: `true` when only a prerelease ships the change, no stable release yet or a repo that publishes only prereleases; `false`: a stable release ships it; `null` with another `ship` or when not known; `release.prerelease` is only the first release's flag), `red`, `reverts` and `reverted_by` (`{oid, pr}`, `null` for none, or `"unknown"`), `reverts_also` (`[{oid, pr}]`: the other commits a squash of several reverts reverts, newest first; `[]` unless `reverts` names a commit), `pr_title` and `pr_author` (`null`: no PR, or not read), `pr_author_kind` (`user`, `bot`, or `unknown`: as GitHub types the PR's author; not read for a row stored before), `size` (`{additions, deletions, changed_files}`, only when the PR is cached, else `null`), `no_pr` (a direct push without a PR, or a force push: it skipped review), `passed_on_retry` (workflows that passed after Git Console saw an earlier attempt fail; never "flaky"), `ci_took_ms` (GitHub Actions push runs only, never all CI), `ci_took_unknown` (why `null`: `no_runs`, `running`: a push run has not finished, it runs or waits, `rerun`, `skipped`, `cancelled`: a cancelled run, whatever else ended, `queue`, `not_reached`: the run list does not reach back to it, `not_settled`: not read 10 minutes after the landing, `expired`: GitHub can have deleted its runs, `not_known`) and `ci_queued_ms` (`null`: not known), `released_after_ms` (how long after it landed its first release was published; only with `ship` `released`, from a GitHub Release's publish time, else `null`), `new` (mapped after the user last looked at its repo in the TUI's Landed; `false` without a look) |
| `red[]` | `workflow`, `red_since` (the first red commit, when older than this one), `red_since_ms` (when that commit landed; `null`: no green run stored), `last_green` (`null`: no green run stored), `runs_from_ms`, `changes` (`[{oid, pr}]`, newest first, at most 5), `changes_total`, `green_again`, `still_red` (red at its newest result, and current), `stale` (as in `red_streaks`), `not_named_after` (the first newer landing whose read rollup does not name the check; a passing rollup is no pass for a check it may not hold; one that names the check as passed is `green_again`). A red that is no longer current is not `still_red` and never green; the commit's own `ci` stays `fail` |
| `branch` | per repo: `repo`, `tip` (newest landed commit), `landed_at_ms`, `ci`, `failed`, `failed_checks` (as in `landed`), `unreleased`: what waits to ship, `{since_tag, prerelease, released_at_ms, commits, oldest_landed_ms, read_at_ms, read_failed}` (`commits`: first-parent commits on the branch above the release placed highest on it, never a moving tag; each merge counts once, so it can be lower than GitHub's compare `ahead_by`; `released_at_ms` `null` for a tag; `read_failed`: a release since `read_at_ms` may be missing), `"no_releases"`, or `"unknown"` (never a guess), `unknown_reason` (`not_read`, `behind`, `unplaced`, `cut`, `none_in_reach`; `null` unless `unreleased` is `"unknown"`); `since_tag` is host text; `release_rhythm` and `release_rhythm_unknown` as in `pr status`, only while `unreleased` counts one commit or more. A record per repo with a row in the window, and per repo in scope with a landing in the last 30 days (from its newest landing); none for a repo where nothing landed in 30 days |
| `release` | per release head among the rows printed, as the TUI's Landed places them, after the `branch` records, in the heads' order; a release with no printed row of its own (above the top row, as with `--since last`, or past the row cap) gets none: `repo`, `tag`, `prerelease`, `released_at_ms` (`null` for a tag), `fixes` (the issues the PRs of its own commits close, as GitHub links them, each `owner/name#n`; `"unknown"`: none known and the list is not whole, never `[]`), `fixes_whole` (`true`: the whole list, so `[]` is no issue; `false`: it may fix more), `trust` (the strictest of its repo's and each `fixes` repo's; `unknown` for a repo Git Console does not store). `tag` and `fixes` are host text |
| `end` | `count` (the rows printed), `total` (the rows in the window; can exceed `count`), `more` (true: the window holds more than the 500 rows Git Console reads, and `--filter` did not test the rest; narrow with `--repo` or `--since`), `next` (`null`: a snapshot has no cursor) |

## `gic next [--sync] [--limit N]`

The PRs that wait on me, one record each, derived from stored facts only.
Three built-in searches feed it (review requested of me, my open PRs, and
others' open PRs I reviewed); `--sync` reads them, then my PRs' details,
and the details of PRs I reviewed that changed or have a thread that
waits on me, first. `--limit N` (1 to 2000) prints only the first N rows; `meta`
still counts the whole queue. Issues too: `issue` rows for the
YOUR ISSUES lane, after `waiting_on_me` (the `covered` ones last of all);
two issue searches (assigned to
me, mentions me) feed them, and `--sync` reads them, then the comments
of at most 10 mentioned issues that changed.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"next"`), `account`, `read_at_ms`, `sources` (`[{source, synced_at_ms, complete, error, total, hidden, waiting_error}]` for `review_requested`, `mine`, `reviewed`; `synced_at_ms: null` means never synced; `total`: matches the host reported, more than the rows read when `complete` is false; `hidden`: PRs the token could not see (SSO); `waiting_error`: why the last read of workflows that wait for approval failed; the rows it did not read have `ci_unknown: not_checked`), `unknown` (`merge_not_read`: my PRs whose merge state was not read; `state_not_known`: my PRs whose CI or review state is not known, also no review decision with what reviewers said not read; `review_not_known`: PRs I reviewed whose latest review of mine is not known; `threads_not_read`: my PRs and PRs I reviewed whose review threads were not read since their last update, or not all held, so a reply may wait on me; `asks_not_known`: my PRs and others' PRs I reviewed or commented on whose comments and reviews' text do not tell whether someone asked me since my last word (not read since the PR's last update, or a list GitHub cut holds no word of mine); `asks_cut`: of them, those whose words were read since their last update but whose last 50 comments or last 50 reviews hold no word of mine, so a sync does not tell more; one PR can be in two of these counts; `prs`: the PRs in any of them, each once), `old_facts` (rows whose merge reason rests on facts more than 5 minutes old), `snoozed` (rows the user snoozed in the TUI), `snoozes_error` (why the snooze file could not be read, with no path: every row is then `snoozed: false`; `null`: the file was read, or there is none), `follows_error` (the same for the follow file: then only my own PRs are known to be followed, so a row of a PR I chose can be missing), `untrusted_fields` |
| `pr` | `id`, `repo`, `number`, `title`, `author`, `author_association`, `author_kind` (as in `pr show`), `state` (`open`, or `merged` for a PR I follow that is off track after its merge), `draft`, `group` (1 review requested, 2 re-review, 3 changes requested or CI failed on mine, my unsent review, or a PR I follow off track, 4 blocked, 5 ready to merge or in the merge queue, 6 threads that wait on me or a word that asks me), `lane` (the TUI's lane: `waiting_on_me`, `your_move` (also my unsent review on a PR that does not ask my review; and a PR I follow that left its path), `returned_to_you` (review threads wait on my reply, or a word asks me, and no reason of the lanes before holds), `working` (a draft only being a draft blocks), `merging` (in the merge queue), `ready_to_merge`; the rows come in lane order), `stale` (waits on my review and its PR's last update is 14 days or more old: it comes after the other rows of its lane), `reasons` (`[{code}]` in group order; codes: `review_requested`, `re_review`, `changes_requested_on_mine`, `ci_failed_on_mine`, `blocked` (with `blockers`, as in `pr status`: only those the author can act on), `in_merge_queue` (with `position`, `state`), `ready_to_merge` (approved and green; approvals by bots alone are not "approved"), `threads_wait_on_me` (with `threads`, `bots`, `since_ms`: review threads that are open, read whole, and whose last sent comment is another account's, on my PR or in a thread I wrote in; `bots` of them end with a bot's comment; `since_ms`: when GitHub sent the oldest of those last comments), `asked` (with `asked_by`, `asked_by_bots`, `since_ms`: a conversation comment or a review's text names me (`@login`, outside code) after my last word on the PR, written by another account and not hidden; `asked_by`: who asked, oldest first, each login once, `null` for a word GitHub gave no account for; `asked_by_bots`: of them, the bots; `since_ms`: when the first such word was written), `unsent_review` (with `comments`, `started_at_ms`: my own review on the PR is not sent yet, as the stored detail read at `facts_read_at_ms` saw it; GitHub shows it to its writer alone, and Git Console never sends or drops it; no such reason when Git Console does not know: no stored detail, or one read before Git Console asked), and of a PR I follow that is off track, its `standing.why`: `main_red_since` (main is red since it landed), `main_failing` (its CI on main fails; main was red before, or nothing proves that it was green), `reverted` (for 7 days), `left_queue`), `gates` (`[{code, count}]`, for a PR that waits on my review, warnings first; `[]` for mine; codes: `workflows_waiting_approval` (with `count`, as the blocker: workflows on the head that wait for a maintainer's approval; GitHub does not say whether you can approve them), `approved_by_bots_only` (GitHub says approved, and every approval is a bot's), `review_dismissed` (my latest review was dismissed; `was_approval` and `by_push` say what and how, `null` when not known), `re_review_asked` (my review was asked again after my latest review), `force_pushed_since_review` (with `count`: force pushes after my review; `more`: true when there are more than `count`), `commits_since_review` (with `count`: commits after the reviewed one; only when no force push came after it); `count` is `null` for the others), `url` (the PR's page on the host; `null`: its repo name does not pass Git Console's URL check), `ci` and `review` (as in `pr list`: the TUI row's CI and review marks), `approvals`, `changes_requested`, `approvals_by_people`, `approvals_by_bots`, `changes_requested_by_people`, `changes_requested_by_bots` (as in `pr list`; the TUI marks an approval with no person's approval), `checked_at_ms` (when the row's review and CI were last read; `null`: never. A read can keep an older CI state: `ci_at_ms` is the age of `ci`), `ci_unknown`, `ci_at_ms` and `ci_runs` (as in `pr status`), `waits_since_ms` (the TUI's WAIT: when my review was asked; in `returned_to_you`, when GitHub sent the oldest reply that waits on me or the first word that asks me was written, the older of the two; in `your_move` and `ready_to_merge`, when the fact that made it my move came to be: the oldest change request whose reviewer is not asked again, the end of the first check that failed, when I started my unsent review, the last of approval, checks, leaving draft and a dismissed review, or that reply or word, the oldest; `null`: one of them is not known, as for a re-review, a blocker or an ask time not read, and always in `working` and `merging`), `updated_at_ms`, `read_at_ms`, `facts_read_at_ms` (when the detail behind `blocked`, `in_merge_queue`, `ready_to_merge`, `threads_wait_on_me`, `asked` or `unsent_review` was read; `null` without such a reason), `old_facts` (true: those facts are more than 5 minutes old, because a refresh failed or the PR is past the 30 details a sync reads; merge state, queue, checks and threads may have changed), `not_seen_since_ms` (the last sync of a search that gives one of its reasons did not return it, so that reason may be gone: the oldest time such a search last returned it; `null`: the last syncs saw it), `snoozed` (the user snoozed it in the TUI with `z` and it has not changed since; it still waits), `read_by_viewer` (GitHub's `isReadByViewer` at the last sync: `false` means activity the user has not read; it follows the notification thread, so `true` can also mean no notification; `null`: not known), `mergeable` (as in `pr status`, from the last sync, or `"unknown"`), `size` (as in `pr status`, or `"unknown"`), `areas` (as in `pr status`, or `"unknown"`), `changed_since_looked` (the PR waits on my review and its head moved since I last opened its diff in the TUI; `null`: never opened, the head is not known, or my own PR), `duplicates` (each issue the PR closes that other open PRs close too, from the issue's own list, so also PRs outside the queue: `[{repo, number, prs, more, read_at_ms}]`, each of `prs` `{repo, number, title, author, author_kind, draft, created_at_ms}`, this PR too when it is among them; Git Console reads a PR's first 3 issues and each issue's first 10 PRs (open, merged or closed), so `more`: GitHub holds more PRs that close it than were read, and there can be more open ones; `[]`: no such issue among those read; `"unknown"`: not read since the PR's last update; a duplicate from another repo makes the row's `trust` the strictest of its repo's and that repo's, `unknown` for a repo Git Console does not store), `approval_old` (approvals count, by accounts with write access and not dismissed, and none is of the head: each is on an older commit, also one no longer in the PR; `/` `approval:old`; from the stored detail read for the head at or after the PR's last update; `null`: not known), `approval_bots_only` (the head's approvals that count are bots' only, by the type GitHub gives each account; `/` `approval:bot`; `null`: not known), `approval_unknown` (why one of the two is `null`: `not_read`, `old_read`, `before_update` (the detail was read before the PR's last update), `cut` (GitHub listed only part of the approvals), `kind_not_known` (an approver of the head has an account type Git Console does not know); else `null`), `after_changes_requested` (what came after the change requests that stand, which `review` does not say: `pushed` (each is on an older commit than the head), `asked_again` (each reviewer is asked to review again); `null`: neither, or not known) |
| `issue` | `id` (`issue:gh:<repo_id>:<number>`), `repo`, `number`, `title`, `author` (the reporter), `author_association`, `author_kind`, `lane` (`your_issues`), `reasons` (codes: `fix_ci_failed` (my PR that closes it failed CI), `fix_changes_requested` (changes asked on my PR that closes it), `fix_review_asked` (a PR that closes it asks my review), `asked` (someone asked me since my last reply: a word after my last one that names `@me` outside code)), `fixes` (`[{reason, repo, number}]`: each closing PR that needs me), `asked_by` (who asked me, oldest first; `null` for a word whose author GitHub did not give, never `ghost`), `asked_by_bots` (of them, the bots), `waits_since_ms` (the first word that asked me, or since when the row of a closing PR that needs me waits, the oldest; `null`: one of them is not known), `updated_at_ms`, `synced_at_ms`, `url`, `snoozed`, `covered` (`true`: each PR in `fixes` has its own `pr` row here with the same reason and no one asked me on the issue, so it is the same work: count it once; such rows come last), `trust` (the strictest of its repo's and each `fixes` repo's). Only stored facts: an issue Git Console could not tell is counted in `meta.issue_unknown` (`fix`, `asks`, `issues`), and `meta.issue_sources` (`assigned`, `mentioned`) says when each search last synced |
| `end` | `count` (rows printed), `more` (true: `--limit` cut the queue), `next` (`null`) |

## `gic next --following [--after CURSOR] [--sync]`

What changed on what the user follows (their own PRs, and the PRs and issues
they chose with `*` in the TUI), from the change log: one `change` record per
event that is news, oldest first. Silent events (what was already so when
Git Console began to follow a change, or when it came back) never show. The log
is filled by a pass after each sync of the TUI, or by `--sync`; a standing is
as old as the pass that stored it, never live.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"next --following"`), `account`, `read_at_ms`, `passed_ms` (when the last pass ended; `null`: none has run in this cache), `since_ms` (without `--after`: the records are the news seen since then, 24 hours before the read; `null` with `--after`), `follows_error` (why the follow file could not be read, with no path: `--sync` then ran no pass; `null`: read, or not needed), `untrusted_fields` |
| `change` | `seq` (its place in the log), `change` (the followed change: `pr:…` or `issue:…`), `pr` (`pr:…`: the PR it is about, the change or an issue's fix), `repo` (that PR's repo; `null`: not stored), `number`, `kind` (`opened`, `ready`, `approved`, `changes_requested`, `checks_failed`, `checks_passed`, `queued`, `left_queue`, `merged`, `closed`, `main_passed`, `main_failed`, `reverted`, `prereleased` (a prerelease holds it; not the end), `released` (a stable release, or the prerelease of a repo that has only ever published prereleases)), `subject` (a head, revert or tip commit, a tag, a time, or the kind itself), `at_ms` (the host's time; `null`: none given), `seen_ms` (when a pass found it), `standing` (`{stage, track, why, ci, release, prerelease, only_prereleases, review}` as the log keeps it; `prerelease` `null` for one stored by an older build; `only_prereleases` `true`: the repo has only ever published prereleases, so a `released` stage is that prerelease, released, marked (pre); `false` for one stored by an older build; `null`: none stored), `standing_read_ms` (when a pass last found the change with that standing; see `meta.passed_ms`), `followed` (`false`: unfollowed or muted since), `next` (`gic pr status <pr>`: what it is now) |
| `end` | `count`, `more` (call again with `next`), `next` (the cursor for `--after`, `v1.<log id>.<seq>`; it goes past silent events; `null` while the cache has no change log). A cursor of another log (a rebuilt cache), or one below events the prune removed, is `cursor_gone` (7): read again without `--after` |

## `gic pr overlap [--repo OWNER/NAME]`

Open PRs in my sections that change the same files, from the cache. Only
PRs on one repo and base branch overlap. Run `gic sync` first for fresh
data.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"pr overlap"`), `account`, `read_at_ms`, `repo` (`--repo`, or `null`), `prs` (open PRs looked at), `repos`, `overlapping` (PRs in a group), `not_known` (PRs whose files are not known), `files_read_at_ms` (the oldest file list), `problems` (why a section's last file read failed), `untrusted_fields`, `trust` |
| `group` | `repo`, `base`, `prs` (`[{id, number, title, author, author_kind, draft, mergeable, ci, ci_unknown, ci_at_ms, ci_runs, updated_at_ms, files_read_at_ms}]`, newest first; `mergeable` is GitHub's for the PR's own head against the base, or `"unknown"`, and says nothing about the other PRs; `ci`, `ci_unknown`, `ci_at_ms` and `ci_runs` as in `pr list`: CI not read is `"unknown"`), `paths` (the files every PR of the group changes) |
| `not_known` | `id`, `repo`, `number`, `title`, `base`, `why` (`not_read`, `cut`: more files than Git Console read, `no_base`), `listed`, `total` (for `cut`). It may overlap: Git Console cannot tell, never "no overlap" |
| `end` | `count`, `more` (false), `next` (`null`) |

## `gic search <TERM>...`

The cached PRs whose title, body, review comments or commit messages hold
every term, best
first: PRs that hold every term as a word in the title or body, then the
rest, newest first. Then the landed commits whose headline holds every
term, ranked the same way. Only the cache: `read_at_ms` on each row says when
Git Console last read that PR. `--limit` caps the list (at most 200); `--after`
and `--sync` are usage errors. Qualifiers narrow it by stored
columns, alone or with terms: `author:x`, `repo:x`, `org:x`, `is:pr`,
`is:commit`, `is:open|closed|merged|draft`, `#123`, `since:7d`; `|` is
OR, `-` excludes (after `--`). A full `repo:owner/name` and `org:x`
match the whole name; other `repo:` values match a part of it. A value
the cache does not know matches neither a qualifier nor its negation.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"search"`), `account`, `read_at_ms`, `query`, `untrusted_fields` |
| `pr` | `id`, `repo`, `number`, `title`, `state` (`open`, `closed`, `merged`), `draft`, `matched_in` (`title`, `body`, `comment`, `commit`, or `null` when the terms matched in different ways), `comment_by` (the comment's author, for `comment`), `commit_oid` (the commit, for `commit`), `snippet` (the text around the match; `...` where it was cut; empty when `matched_in` is `null`), `words` (every term matched as a word in the title or body), `updated_at_ms`, `read_at_ms` (when Git Console read the PR row), `matched_read_at_ms` (when Git Console read the text that matched: the same as `read_at_ms` when the title and body hold every term; for a comment or a commit message, the last detail read, which can be much older. Use this one as the age of the match) |
| `commit` | a landed commit: `repo`, `oid`, `headline`, `snippet`, `pr` (the number it landed through, or `null`), `pr_known` (`false`: the PR link is unknown; `true` with `pr: null`: the host confirmed no PR), `author`, `landed_at_ms`, `words` |
| `end` | `count` (records printed), `total` (every PR that matched), `commits_total` (every landed commit that matched), `more` (true when either list was cut), `next` (`null`: no cursor) |

## `gic ci rerun <PR> [--confirm <PLAN_ID>]` (ADR 0024)

A write. It reads the PR from GitHub, then every workflow run of its head
that ended with a job that did not pass. Without `--confirm` nothing is
sent and the exit status is 6 (0 when nothing failed); `meta.plan_id`
names what it would send. `--confirm <plan_id>` sends each run once, one
at a time; the exit status is 1 when one is `unknown` or `failed`, and 5
(`rate_limited`) or 3 (`auth`) when a rate limit or a refused token
stopped the rest. When
the head or a failed run (or its attempt) changed since the dry run,
nothing is sent and the exit status is 11 (`plan_stale`).

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"ci rerun"`), `account`, `read_at_ms`, `pr`, `pr_id` (the stable `pr:gh:…` ID), `head`, `confirm`, `plan_id`, `sent_before` (only when Git Console sent this same write in the last 30 days: `times`, `at_ms`, `outcome` `sent` or `unknown`), `untrusted_fields` |
| `rerun` | `run_id`, `workflow`, `attempt` (before), `commit`, `jobs` (the jobs that did not pass), `outcome` (`would_rerun`, `started`, `accepted`, `unknown`, `failed`, `not_sent`: an earlier re-run hit a rate limit or a refused token, so the rest was not sent), `new_attempt` (for `started`), `message` (for `unknown`, `failed` and `not_sent`) |
| `end` | `runs`, `sent` (a re-run request went out: false for a dry run, when no run failed, or when every run was `not_sent`) |

## `gic pr approve|request-changes|comment|reply|resolve|unresolve|ready|draft|request-review|merge|close|reopen` (ADR 0019)

Review writes. Each reads the PR and what the write depends on from
GitHub. Without `--confirm` nothing is sent and the exit status is 6;
`meta.plan_id` names the write. `--confirm <plan_id>` sends it once; the
exit status is 0 when GitHub said it was done, 1 when the answer was lost
(`unknown`). When the head, the text, the thread, the reviewer or the
pending review changed since the dry run, nothing is sent and the exit
status is 11 (`plan_stale`). A plan goes out once: the same `--confirm`
again, also after a lost answer, is 11 and sends nothing. When GitHub refuses the write as it is (a
moved head, a merge method the repo does not allow), nothing was applied
and the exit status is 12 (`host_refused`). A text with a
character a person cannot see (Unicode Tags, variation selector runs,
bidi or zero-width characters, Hangul fillers, other control
characters) is refused before anything is sent
(2); line breaks, tabs and emoji sequences pass. Spaces other
than U+0020 (no-break, narrow no-break, ideographic …) become plain
spaces: `write.spaces_replaced` counts them, `lines` says it, and the
plan is of the text with plain spaces. In agent mode,
`--confirm` (here and for `ci rerun`) also needs the user's opt-in,
`GIC_ALLOW_WRITES=1` or `[safety] agent_writes = true`; else exit 8
(`read_only`) and nothing is read or sent. `gic schema "pr
write"` prints the records.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (for example `"pr reply"`), `account`, `read_at_ms`, `pr`, `pr_id`, `head`, `confirm`, `plan_id`, `sent_before` (only when Git Console sent this same write in the last 30 days: `times`, `at_ms`, `outcome` `sent` or `unknown`), `untrusted_fields` |
| `write` | `action` (`approve`, `request_changes`, `comment`, `line_comment`, `reply`, `resolve`, `unresolve`, `ready`, `draft`, `request_review`, `merge`, `close`, `reopen`), `thread`, `reviewer`, `merge` (for `merge`: `queue`, `auto_merge` or `merge`), `method` (`merge`, `squash` or `rebase`; none for the queue), `body` (the text as sent: spaces other than U+0020 made plain), `spaces_replaced` (how many), `place` (for `line_comment`: `path`, `line`, `side` `new` or `old`, and for a range `start_line`, `start_side`), `lines` (what the write does, as the TUI asks it), `outcome` (`would_send`, `sent`, `unknown`), `message` (for `unknown`) |
| `end` | `sent` |

## `gic issue list|show|status`

From the cache; `--sync` reads GitHub first. Host text: the fields in
`meta.untrusted_fields`. Every `"unknown"` comes with a `*_unknown`
field that says why (`not_read`, `not_known_value`, `more_than_read`,
`no_decision`, `new_value`, `no_merge_commit`, `not_placed`,
`revert_not_known`, `revert_reverted`, `revert_undone_not_known`,
`revert_release_not_known`, `not_given`). `fix` and `ship`
come from the same code as the TUI's issues view. A PR or issue of
another repo (`fix_pr`, `ship_pr`, `closed_by_pr`, `duplicate_of`,
`fixes[].pr`) carries that repo's name: the record's `trust` is the
strictest of the issue's repo and each repo it names, `unknown` for a
repo Git Console does not store, and `meta.trust` counts it. Each
`fixes` entry takes its own PR's repo.

| Command | Record | Fields |
|---|---|---|
| `issue list` | `meta` | `schema`, `command`, `account`, `read_at_ms`, `tab`, `tab_query`, `repo`, `synced_at_ms`, `complete`, `error`, `total`, `rows`, `untrusted_fields`, `trust` |
| | `issue` | `id`, `repo`, `number`, `title`, `url`, `state` (`open`, `closed`), `state_reason` (`completed`, `not_planned`, `duplicate`, `reopened`, `null`: none, `unknown`), `author`, `author_association`, `author_kind`, `labels`, `labels_total`, `assignees`, `assignees_total`, `comments`, `fix` (`merged`, `failing`, `approved`, `open`, `draft`, `closed`, `no_linked_pr`, `unknown`), `fix_unknown`, `fix_pr`, `fixes_total`, `ship` (`released`: a stable release holds the fix, or a prerelease in a repo that publishes only prereleases, with `prerelease` `true`, `prereleased`: only a prerelease does, not released yet, `unreleased`, `no_releases`, `reverted`, `merged_open`, `not_claimed`, `not_merged`, `no_fix`, `unknown`), `ship_unknown`, `ship_pr`, `release` (a tag, or `null`), `prerelease`, `reverted_by` (with `release`: the commit that reverts the fix after that release, or `null`), `reverted_by_unknown` (`true`: Git Console cannot tell whether a commit reverts the fix; then `reverted_by` is `null`), `moved_to`, `created_at_ms`, `updated_at_ms`, `closed_at_ms`, `read_at_ms`, `trust` |
| | `end` | `count`, `more` (cut by `--limit`), `next` |
| `issue status` | `meta` | `schema`, `command`, `account`, `read_at_ms`, `issue`, `issue_id`, `synced_at_ms`, `fixes_synced_at_ms`, `untrusted_fields`, `trust` |
| | `status` | as `issue` above, and `closed_by` (`pr`, `commit`, `no_closer`, `project`, `unknown`; `null` while open), `closed_by_pr`, `closed_by_commit`, `closed_by_actor`, `duplicate_of`, `fixes`: each `pr`, `author`, `state`, `draft`, `merged_at_ms`, `merge_commit`, `ci`, `review` |
| `issue show` | `meta` | `issue`, `issue_id`, `synced_at_ms`, `detail_synced_at_ms` (`null`: comments never read), `comments_total`, `comments_stored`, `max_bytes`, `include_hidden` |
| | `issue`, `body`, `comment` | as `pr show`, with `author_association`, `issue_type` and `fields` (`unknown` on GitHub Enterprise Server) |
| | `end` | `count`, `bytes`, `comments_left_out`, `comments_not_read`, `hidden_left_out`, `truncated` |

## `gic issue comment|label|assign|close|reopen|transfer` (ADR 0019)

Issue writes, on the rule of the review writes: without `--confirm`
nothing is sent (exit 6); `--confirm <plan_id>` sends each step once,
only when the issue is unchanged on GitHub since the dry run and the
write is the same (else 11, `plan_stale`). `gic schema "issue write"`
prints the records.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (for example `"issue close"`), `account`, `read_at_ms`, `issue`, `issue_id`, `updated_at` (GitHub's, when planned), `state`, `confirm`, `plan_id`, `sent_before` (as in a review write), `untrusted_fields`, `trust` (a transfer: the stricter of both repos; a duplicate in another repo: the stricter of the issue's repo and the duplicate's, `unknown` for a repo Git Console does not store) |
| `write` | `action` (`comment`, `label`, `assign`, `close`, `reopen`, `transfer`), `body`, `spaces_replaced`, `add`, `remove` (labels or logins), `reason` (`completed`, `not_planned`, `duplicate`), `duplicate_of`, `to`, `moves` (a transfer), `moved_to` (where the issue lives after a sent transfer), `lines`, `skipped` (parts that change nothing, not sent), `steps` (each `mutation`, `outcome`: `would_send`, `sent`, `unknown`, `failed`, `not_sent`, and `message`), `outcome` (`would_send`, `sent`, `unknown`, `partly_sent`) |
| `end` | `sent` (a step was sent, or its answer was lost and it may have applied) |

## `gic ci failures <PR>`

Why a PR's CI failed, read from GitHub now: `meta`, one `annotation` per
annotation on code, one `job` per failed check, `end`. The text of all
records fits in `--max-bytes` (32768 by default).

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"ci failures"`), `account`, `read_at_ms`, `pr`, `pr_id`, `head`, `checks_at_ms`, `checks_complete` (`false`: GitHub listed more checks than Git Console read, so a failure may be missing), `max_bytes`, `untrusted_fields`, `trust` |
| `annotation` | `check`, `job_id`, `app_id` (as in its `job`), `path`, `line`, `end_line`, `level` (`failure`, `warning`), `title`, `message`, `trust` |
| `job` | `check`, `workflow` (`null`: another app's check), `job_id`, `app_id` (the app that reported the check: its database ID, which a rename keeps; two apps' checks of one name are two jobs; `null`: not known, as for a commit status, a private app, or a check stored before Git Console read apps), `conclusion` (GitHub's, verbatim), `url`, `log` (`read`; `none`: no log here, open `url`; `not_read`: over 10 failed jobs; `failed`: see `log_error`), `log_error`, `annotations_error`, `bytes_total`, `bytes_skipped` (the start of a big log that was not read), `lines_total`, `windows` (`[{from_line, to_line, text}]`, around each error, in log order), `tail` (the failing step's last lines, or `null`), `truncated`, `base_state`, `base_oid`, `base_read_at_ms`, `base_finished`, `base_error`, `push_range`, `trust` |
| `end` | `jobs`, `annotations`, `bytes` (text printed), `truncated` (something did not fit, or a job was not read) |

Is the failure the PR's? Each `job` says how the same job
(workflow and job name, another app's check name from the same app (a
check with no app, such as a private app's, matches by name only when
the commit has no run of the job's app), or a status's context) is on the tip of the PR's base branch now, read at
`base_read_at_ms` (`base_oid` is that tip):

| `base_state` | Meaning |
|---|---|
| `red` | It fails on the base too: the failure may not be the PR's. |
| `green` | It passes on the base tip: the failure is likely the PR's, a flaky test, or the base fixed it after the PR branched: merge the base first. |
| `running` | It runs on the base now. `base_finished` (`{state: red or green, oid, behind}`) names its newest finished run in the 4 commits below the tip; `null`: none finished, or a commit below was not read (then `base_error` says which). |
| `not_run` | The tip ran no such job and its CI ended (other job names, a job only for PRs, a renamed job, or no CI on GitHub): no comparison. Never read it as green. |
| `unknown` | Not read, the read failed (`base_error`), the job was cancelled or skipped there, the job is not there yet while its workflow (for another app's check or a status: anything) still runs on the tip, or the tip's CI history may have expired. |

`push_range` holds the PR's pushes (versions, as `xray pr` numbers them)
from its last green run of the job to its first red one:
`{last_green, first_red, pushes_between, complete, error}`. Each push is
`{version, head, pushed_at_ms}`: `version` is `null` for a group whose
push boundaries are not known, `head` is `null` when GitHub collected it
after a force push. `last_green: null` means no green run in the pushes
looked at. `pushes_between` (oldest first) had no result: cancelled,
skipped, no run found, or the head collected; the failure came with one
of them or with `first_red`. `complete: false`: not every push was
looked at (more than 10 heads to read, a cut list, a push boundary not
known, or a failed read: see `error`). On a fork PR with no force push
GitHub records no push facts: all its pushes are one group, so
`first_red` is that group (`version: null`) and `complete` is false;
the range then says only that the job failed on the head. A new base
can make a job red with no change of the PR's own: compare with
`base_state`.

## `gic ci`

The TUI's CI board, from the cache: what is red in the user's work.
`--sync` reads `next --sync`'s searches and details, then the user's
world, as `landed --sync` does. Records come in the board's order: `pr`,
then `branch` (red, then passed on a re-run), then `queue`. What Git Console
does not know is counted in `meta`, never listed and never passing.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"ci"`), `account`, `read_at_ms`, `mine_synced_at_ms` (the last good sync of my open PRs; `null`: never), `mine_complete` (`false`: that sync may miss a PR; `null`: never synced), `mine_error` (the code of the last failed sync; `null`: it did not fail), `mine_total` (my open PRs held), `mine_unknown` (of them, those whose CI is not known), `branches` (repos of my world with a landed sync), `branches_unknown` (of them, those with no settled CI in their newest landings), `landed_synced_at_ms` (the stalest landed sync; `null`: a repo never synced), `failing_repos` (repos whose last landed sync failed: their branch rows keep the older sync's time; as in `landed`), `unsynced_repos` (repos never synced: not on the board), `mine_left_out` (my PRs not listed: `--json` and `--ndjson` keep the rows under 54 KiB of JSON, so that the board fits an MCP result; past that each PR lists at most 5 checks, then rows keep their place in this order while they fit: my failing PRs, red default branches, my running and waiting PRs, my PRs in a merge queue, branches green after a re-run; the rows listed keep the board's order; 0 in most boards; `gic pr list --mine --ndjson` lists all my open PRs with their CI), `branches_left_out` (default branches not listed, as `mine_left_out` says; `gic landed --ndjson` lists them), `queue_left_out` (my PRs in a merge queue not listed; `gic next --ndjson` lists them in the lane `merging`), `untrusted_fields`, `trust` |
| `pr` | my open PR whose CI fails, runs or waits: `id`, `repo`, `number`, `title`, `author`, `author_association`, `author_kind`, `draft`, `head`, `ci` (`failure`, `error`, `pending`, `expected`: waiting, as workflows that wait for approval or a required check that has not reported yet), `ci_runs` (with `ci` `pending`, `running` when a check run of the head is `IN_PROGRESS`, `waiting` when each check that has not finished is a run that waits to start, from checks read for `head` no earlier than `ci_at_ms`; `null`: they do not say, so Git Console does not know whether the checks run or wait, or `ci` is not `pending`), `ci_at_ms` (as in `pr status`), `waiting` (workflows on the head that wait for a maintainer's approval; `null`: not read), `facts_read_at_ms`, `checks` (the checks that need a look, worst first: `failing`, `running`, `waiting`, `pending`, `unknown`, `cancelled`, each as a `check` record of `gic ci <PR>` without `trust`; `"unknown"`: no detail read; `[]`: the last detail read shows none; at most 10, or 5 on a board over 54 KiB), `checks_left_out` (checks that need a look beyond those in `checks`: `gic ci <PR>` lists them; `null`: no detail), `checks_head` (the head they are for), `checks_stale` (they are for an older commit than `head`), `checks_complete` (`false`: GitHub's list was cut; `null`: no detail), `checks_at_ms` (`null`: no detail), `updated_at_ms`, `trust` |
| `branch` | a default branch: `repo`, `state` (`red`: its newest settled CI fails; `passed_on_retry`: it passes, after an attempt Git Console saw fail), `tip` (its newest landed commit with settled CI), `headline`, `landed_at_ms`, `pr`, `ci` (`fail` or `pass`), `failed`, `failed_checks`, `passed_on_retry`, `red` (as in `landed`), `newer` (newer landings whose CI runs or is not known), `red_since` (the first red commit after the last green run; `null`: not known, as when no green run is stored), `red_since_ms` (when it landed; `null`: not known), `synced_at_ms` (the repo's last landed sync; `null`: never), `trust` |
| `queue` | my PR in a merge queue: `id`, `repo`, `number`, `title`, `position`, `state` (GitHub's, verbatim), `eta_secs`, `read_at_ms`, `trust` |
| `end` | `count`, `more` (false), `next` (`null`) |

## `gic ci <PR>`

One PR's checks from its stored detail, as the TUI's checks view shows
them (`--sync` reads the detail from GitHub first; without one:
`not_found`, exit 4). `gic schema ci checks` prints their schema.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"ci checks"`), `account`, `read_at_ms`, `pr`, `pr_id`, `head` (the PR's head now), `ci`, `ci_unknown` and `ci_at_ms` (as in `pr status`), `checks_head` (the head the checks are for), `checks_stale` (for an older commit than `head`), `checks_at_ms`, `synced_at_ms` (when the detail was read), `checks_total` (GitHub's count), `checks_complete` (`false`: GitHub's list was cut, so a failure may be missing), `replaced` (older runs a newer run of the same check replaced: not printed, as GitHub's merge box does not count them), `waiting` (workflows that wait for approval; `null`: not read), `needs_look` (`--needs-look`: only the checks that need a look are printed), `left_out` (checks that need a look but were not printed, so that a large PR fits an MCP result: `--needs-look` prints at most 20 checks that have not finished (running, waiting or pending), and stops after 48 KiB of check rows, in the list's order: failing, running, waiting, pending, unknown, cancelled, then by name; per state it is `counts.<state>` less the printed `check` records of that state; 0 without `--needs-look`), `counts` (`{failing, running, waiting, pending, unknown, cancelled, passing, skipped}`: every check, printed or not: `running` counts only check runs that are `IN_PROGRESS`), `checks_end` and `checks_end_unknown` (as in `pr status`; left out when no check runs), `untrusted_fields`, `trust` |
| `check` | the newest run of one check, worst first, then by name: `name`, `workflow` (`null`: another app's check or a commit status), `event` (verbatim; `null`: not read), `kind` (`run` or `status`), `state` (`failing`, `running`: a check run that is `IN_PROGRESS`, `waiting`: a check run that is `QUEUED`, `WAITING`, `REQUESTED` or `PENDING`, `pending`: a commit status that is `PENDING` or `EXPECTED`, which has no run status, `unknown`, `cancelled`, `passing`, `skipped`), `status` and `conclusion` (GitHub's, verbatim: they say what an `unknown` state is), `started_at_ms`, `completed_at_ms`, `url`, `required` (GitHub's own `isRequired` for the PR where Git Console's read asked it, for checks of the PR's head; else `true`: the base branch's rules name it and take its app, or it has no known app (a status, a private app), so it must pass before the PR merges; `false`: the rules, read whole, do not, or take only another known app's check of the name; `null`: not read for the PR's head, or GitHub listed them in part, as `pr status` says `required_checks: "unknown"`; also every check of an older head, `checks_stale: true`), `required_from` (which one gave `required`: `github`, GitHub's `isRequired`, asked by a read of this PR alone; `rules`, Git Console matched the base branch's rules; `null` when `required` is `null`), `attempt` (the workflow run's attempt: 1, or more after a re-run; `null`: another app's check or a status, a GitHub Enterprise Server, or stored before Git Console read it), `description` (what the check says it found: a check run's output title or a status's description; host text; `null`: none, or stored before Git Console read it), `time_left` (only on a running check: `{started_at_ms, ran_ms, p50_ms, p90_ms, half_left_ms, p90_left_ms, longer_than_usual, runs, from_ms, to_ms, source, rule}`: how long it had run at `checks_at_ms` against the check's passing runs on other heads of the repo in 30 days, from PRs whose detail Git Console read (`source: check_history`); `half_left_ms` and `p90_left_ms` are `null` once it ran longer, never negative; `"unknown"` with `time_left_unknown`: `not_a_run`, `no_start`, `not_read`, `too_few` (under 10 runs), `too_wide` (the 90th percentile over 3 times the median)), `trust` |
| `end` | `count`, `more` (false), `next` (`null`) |

No `check` record with `meta.ci: "unknown"` is not "no checks": the CI
history may have expired, or it was not read.

## `gic pr threads <PR>`

A PR's review threads from the cache (`--sync` reads GitHub first):
`meta`, one `thread` each, `end`. Threads come in the order GitHub sent
their newest comment, and each thread's comments in that order too;
pass `end.next` to `--after` for only what is new since. A comment
drafted in a review before the cursor and sent after it is new. The cursor is `t2.<sent ms>.<id>`; a `t1.<id>` cursor from
before still works, by comment ID.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"pr threads"`), `account`, `read_at_ms`, `pr`, `pr_id`, `synced_at_ms`, `threads_total`, `threads_complete` (`false`: some are missing: over 1,000 threads, or threads with many comments), `unresolved`, `after`, `max_bytes`, `untrusted_fields`, `trust` |
| `thread` | `id` (`PRRT_…`: what resolving it needs), `path`, `line` (`null` when outdated), `original_line`, `start_line` (the first line of a comment on several lines, in the current diff; `null` for one line; it can be set when `line` is `null`, and is then no line of the current diff), `side`, `resolved`, `outdated`, `viewer_can_resolve` and `viewer_can_unresolve` (each `true`, `false` or `"unknown"`; GitHub gives one for each direction, so a resolved thread says `viewer_can_resolve: false`), `comments_total`, `comments_left_out`, `comments_filtered` (0 here; `agent-context --trusted-only` sets it), `comments`, `hunk` (the diff's last 8 lines), `hunk_truncated`, `hidden_chars` (hidden characters of those lines: variation-selector runs, Tags, bidi and zero-width characters, spaces other than U+0020; not emoji sequences, joiners in words, subdivision flags or a file's byte-order mark; also those of a part the 2 KB cut drops, when `hunk_truncated`; not 0 means the code hides text from a reader of the page), `trust` |
| `comments[]` | `id`, `author` (`null`: GitHub gave no account), `author_kind` (as in `pr show`), `association` (`OWNER`, `MEMBER`, `COLLABORATOR`, `CONTRIBUTOR`, `NONE`, … verbatim, or `"unknown"`), `created_at_ms` (when it was written; a review's comment is drafted first), `published_at_ms` (GitHub's `publishedAt`, verbatim: when it was sent with its review; `null`: not known, as for a comment stored before Git Console read it; GitHub can date it before `created_at_ms`, and others could first see the comment at the later of the two), `new` (after the cursor), `body` (at most 4 KB), `body_truncated`, `hidden_markup`, `code_hidden_chars` (hidden characters cleaning took out of the body's code blocks, also in a part the cut drops; a ```suggestion block's count is text GitHub's "Commit suggestion" commits) |
| `end` | `count`, `matched`, `bytes`, `more` (a thread did not fit: call again with `--after next`), `next` (the cursor: `t2.<sent ms>.<id>`, the newest comment printed, or the cursor given when nothing is new) |

## `gic xray pr <PR>`

A PR's commits, each with the review threads written on it, from the
cache (`--sync` reads GitHub first): `meta`, a `version` record before
the commits of each version, one `commit` each (oldest
first), a `gone` record per commit a force push took out of the PR, a
`not_known` record per reason a thread's commit is not known, `end`.
Each thread is in exactly one record. `--limit N` (1 to 250) prints at
most N commits; `version` records do not count. A version comes on the
page with its first commit; one with no listed commits (replaced or
collected) comes before the next version that has some, or on the last
page. Pass `end.next` with `--after` for the next page. Only the last
page holds `gone` and `not_known`. After a push, a new base or
a new read of the threads the cursor is `cursor_gone` (7): start again
without `--after`.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"xray pr"`), `account`, `read_at_ms`, `pr`, `pr_id`, `synced_at_ms` (the threads' read), `commits_read_at_ms`, `commits_head`, `commits_current` (`true`, `false`: the PR has a newer head or base, or `"unknown"`), `commits_total`, `commits_listed`, `commits_complete` (`false`: GitHub lists at most 250), `commits_left` (listed commits after this page), `threads_total`, `threads_stored`, `threads_complete`, `open_threads`, `versions_read_at_ms` (`null`: the commits were stored before Git Console read versions; no `version` records, `--sync` reads them), `push_boundaries` (`known`, `partly_known`, `not_known`; `null` with no versions), `force_pushes`, `unplaced_reviews` (reviews on a commit no version holds), `untrusted_fields`, `trust` |
| `version` | `number` (from 1, counting only the versions push facts name; `null`: a group whose push boundaries are not known), `after` (a group: the number before it), `how` (`opened`, `push`, `force_push`, `not_known`), `head` (`null`: collected), `headline` (a replaced head's message), `pushed_at_ms`, `pusher`, `replaced`, `commits` (`listed`, `not_listed`: replaced by a force push, `collected`: GitHub collected them; never "no change"), `listed_commits`, `first_position`, `last_position`, `ci` (the head commit's own rollup, or `"unknown"`; it does not count workflows that wait for approval), `reviews` (`author`, `state`, `submitted_at_ms`, `commit`), `reviews_complete` (`false`: GitHub lists the newest 100 and this version may have older ones), `new_since_my_review` (`true`, `false`, `"unknown"`; `false` when I never reviewed), `my_review`, `trust` |
| `commit` | `position` (from 1), `oid`, `headline`, `author` (the GitHub login, as in the other commands; `null`: no linked account), `author_login` (the same as `author`), `author_name` (the git name), `authored_at_ms`, `committed_at_ms`, `additions`, `deletions`, `files` (a count, or `"unknown"`), `threads`, `open_threads`, `thread_ids` (`PRRT_…`), `version` (its version's number; `null` in a group or with no versions), `ci` (its rollup, or `"unknown"`: inside one push usually only the newest commit has CI), `trust` |
| `gone` | `oid` (no longer in the PR), `why` (`null`), `threads`, `open_threads`, `thread_ids`, `trust` |
| `not_known` | `oid` (`null`), `why` (`not_read`: stored before Git Console read thread commits, `--sync` tells; `no_commit`: GitHub names none; `beyond_list`: the list was cut at 250; `old_list`: the commits were read for an older head or base, or the PR's head is not known, so a commit pushed or retargeted in since may be the thread's; `--sync` tells), `threads`, `open_threads`, `thread_ids`, `trust` |
| `end` | `count`, `more` (`true`: commits after this page), `next` (the cursor for `--after`; `null` on the last page) |

## `gic xray compare <PR> <A> <B>`

Two versions of a PR compared, from the cache (`--sync` reads the PR,
its commits and the compare first, and counts an amended history's
lines): `meta`, one `file` record per file the PR changed (by path),
then with `--all` the files that only moved with a new base and the
files only the new base changed, `end`. `A` and `B` are `vN` (the
numbers `xray pr` prints) or a head oid (whole, or 7+ hex characters of
a version's head); the older comes first. A number names a version as
Git Console stored the versions, so `meta` always gives both heads: pass them to
repeat the exact compare. `--limit N` (1 to 300) prints at most N
files; pass `end.next` with `--after` for the next page, with the same
`--all`. After the compare is read again the cursor is `cursor_gone`
(7). No stored compare: `not_found` (4), `--sync` reads it.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"xray compare"`), `account`, `read_at_ms`, `pr`, `pr_id`, `a_head`, `b_head` (the older head and the newer), `a_version`, `b_version` (`null`: not a numbered version), `versions_read_at_ms` (`null`: no versions stored), `compared_at_ms` (when GitHub was read), `how` (`pushed`: one merge base, a plain push; `rewritten`: one merge base, amended or squashed; `new_base`: the merge bases differ; `base_not_known`: a head is in the base), `base_oid`, `a_merge_base`, `b_merge_base`, `rebase_only` (`true`: after a new base nothing of the PR's own changed), `complete` (`false`: stopped at 300 paths), `own_complete` (`null` with one merge base), `totals` (`additions`, `deletions`, `not_counted`, `was`: after a new base the PR's own change at the older version) or `null`, `no_totals` (why `totals` is `null`: `base_not_known`, `own_not_read`, `own_list_cut`, `to_count`, `not_known`), `pr_files`, `moved_files`, `base_files` (counts; listed only with `--all`), `to_count` (files Git Console still counts: `--sync`), `files_listed`, `files_left`, `untrusted_fields`, `trust` |
| `file` | `group` (`pr`, `moved`, `base`), `path`, `previous_path`, `status`, `change` (`A`, `D`, `M`, `R`, `C`, `=`, `?`), `dir`, `additions` and `deletions` (one merge base: between the two heads; else `null`), `own_now` and `own_was` (after a new base, for the PR's files and those that only moved: `additions`, `deletions` of the PR's own change at the newer and the older version; else `null`), `not_counted` (`null` with counts; else why: `directory`, `to_count`, `base_not_known`, `base_not_checked`, `own_list_cut`, `own_not_read`, `binary`, `too_large`, `not_text`, `not_given`, `not_utf8`, `not_known`, `moved` (no own sizes stored), `base`), `changed_by_pr` (`true`, `false`, or `"unknown"`: GitHub sent no patch to tell, or a head is in the base), `trust` |
| `end` | `count`, `more`, `next` (the cursor for `--after`; `null` on the last page) |

## `gic xray path <OWNER/NAME> <PATH>`

A path of a repo, from the cache (`--sync` reads GitHub first): the open
PRs that touch it, the PRs merged on the default branch in the window
(`--since`, 30 days by default, by merge time), its CODEOWNERS rule, who
wrote and reviewed those PRs, and the files that change with it. A path
matches a file that is the path or under it. Renames are not followed.
`meta`, then for each section a `section` record and its rows, `end`.
Never read "nothing" into a section that is not `complete`.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"xray path"`), `account`, `read_at_ms`, `repo`, `path`, `since_ms`, `from_ms` (the window's start), `path_kind` (`file`, `folder`, `missing`: not on the default branch now, `other`: a submodule; `"unknown"`: not read for this path), `path_kind_read_at_ms`, `branch`, `renames_followed` (`false`), `untrusted_fields`, `trust` |
| `section` | `name` (`open_prs`, `merged_prs`, `owners`, `recent_hands`, `co_change`), `state` (`complete`, `partial`, `cut`, `unknown`, `not_read`), `read_at_ms`, `why` (`files_not_known`, `not_read`, `window_not_read_whole`, `file_lists_cut`, or the owners verdict; `null` when complete), `sync_needed`, `rows`; open_prs: `looked_at` (the repo's open PRs in your sections), `not_known`, `problems`; merged_prs: `covered_from_ms`, `covered_to_ms`, `cut` (PRs with more than 100 files that do not list the path: they may touch it); recent_hands: `reviews_cut`; co_change: `base` (the PRs that count), `left_out` (larger PRs), `total`, `min_prs` (3), `max_pr_files` (50). Other fields `null` |
| `open_pr` | `id`, `number`, `title`, `author`, `author_association`, `author_kind`, `draft`, `ci`, `ci_unknown`, `ci_at_ms`, `review`, `mergeable` (as in `pr list`), `paths` (its files on the path; a PR whose cut file list names the path is here), `files_read_at_ms`, `updated_at_ms`, `trust` |
| `open_not_known` | `id`, `number`, `title`, `why` (`not_read`, `cut`, `no_base`), `listed`, `total`, `trust`: it may touch the path |
| `merged_pr` | `pr` (`owner/name#N`), `number`, `title`, `author`, `author_kind` (`user`, `bot`, `unknown`), `merged_at_ms`, `merge_oid`, `paths`, `files_listed`, `files_total`, `landed` (whether `gic landed` holds its merge commit), `ci_on_branch`, `release`, `reverts`, `reverts_also`, `reverted_by`, `ship`, `ship_unknown`, `ship_prerelease` (as in `landed`; `"unknown"` and `null` when `landed` is false), `trust` |
| `owners` | `verdict` (`rule`, `no_rule`: no owner, `no_file`: the repo has no CODEOWNERS, `file_errors`, `errors_not_read`, `lines_not_read`, `unreadable`, `folder`: the path is a folder, see `rules`, `not_a_file`: not on the default branch now, or a submodule, `not_read`: the facts or the path's kind not read), `file`, `line`, `pattern`, `owners` (empty with `rule`: the rule leaves the path without an owner), `lines` (the lines with errors, or that Git Console cannot read as GitHub does), `why` (`too_large`, `binary`, `too_complex`: its patterns take too long to match; for `not_a_file`: `missing`, `other`), `rules` (with `folder`, else empty: the first 100 rules that can decide the owners of a file in it, in the file's order: `line`, `pattern`, `owners`, `every_file` (it matches every file there); the last rule that matches a file wins; empty `owners`: that rule leaves its files without an owner), `rules_total` (how many there are; 0: no file in it has an owner; else `null`), `trust` |
| `hand` | `login`, `kind` (`user`, `bot`, `unknown`, as GitHub types the account), `wrote` (`number`, `merged_at_ms`), `reviewed` (`number`, `state` verbatim, `at_ms`), `last_at_ms`, `trust`: dated facts, newest first, not a ranking |
| `co_change` | `path`, `count` of `of` merged PRs that changed both, `prs`, `trust`: counts, never a probability |
| `end` | `count`, `more` (`false`), `next` (`null`) |

## `gic shipped [--since 7d|30d|90d] [--sync]`

My PRs of the window, from the cache (`--sync` reads GitHub first: four
searches for my PRs merged, closed without a merge, and opened in the
window, and those still open from before it). `meta`, one `count` record per word, one `pr` record per PR
(newest opened first), `end`. `--repo`, `--head-prefix` and `--label`
choose rows; the counts follow them. A count whose search is not
`complete` is a floor: never read "no more" into it. `release_not_known`
and `waiting_not_known` are not known, never "no". `complete` is complete
for what this token can see (`meta.reach`): GitHub leaves out of the rows
and the count the repos the token cannot reach. A draft never waits on
me.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"shipped"`), `account`, `read_at_ms`, `census_read_at_ms` (how old the counts are), `since_days`, `from_ms`, `to_ms`, `filter` (`repo`, `head_prefix`, `label`, `not_known`: PRs the filter cannot decide, in no count), `reach` (`token`: `classic`, or `unknown` when GitHub named no scopes; `scopes`, `private_repos`), `searches` (`search`: `merged`, `closed`, `created`, `open_before`; `complete`, `read`, `total`, `hidden`), `untrusted_fields`, `trust` |
| `count` | `word` (in order: `opened`, `merged`, `released`, `reverted`, `revert_not_known`, `not_seen_in_release`, `merged_elsewhere`, `release_not_known`, `closed`, `open`, `waiting_on_you`, `waiting_not_known`, `open_before`, `waiting_on_you_before`, `waiting_not_known_before`, `prereleased`), `count`, `complete` (every count complete: its search complete, and the filter left none of its rows out as not known), `prs` (URLs). `open`: opened in the window and still open; `open_before`: still open, opened before it. `merged` = `released` + `prereleased` + `not_seen_in_release` + `merged_elsewhere` + `release_not_known`; `released` is a stable release, or the prerelease of a repo that has only ever published prereleases (its `standing.prerelease.only_prereleases` is `true`) |
| `pr` | `id`, `url` (stable), `repo`, `number`, `state`, `draft`, `created_at_ms`, `merged_at_ms`, `closed_at_ms`, `head_ref`, `base_ref`, `merge_commit`, `labels`, `labels_whole`, `standing` (as in `pr status`; a PR closed without a merge has stage `closed`; `"unknown"` for an open PR Git Console holds no row of), `standing_unknown` (`not_held`, or `null`), `counts`, `trust`. No title |
| `end` | `prs`, `complete` (every count complete: its search complete, and the filter left none of its rows out as not known) |

## `gic status`

Three counts from the cache only (never GitHub): followed changes off
track, my open PRs that wait on me, my merged PRs not seen in a release.
`meta`, one `part` record per part, `end`. A `count` of `"unknown"` is
not known (no census stored: `gic shipped --sync` reads one), never 0. A
part with `complete: false` and a `floor` is at least that many: never
read "no more" into it. `gic status --line` prints `end.line` alone.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"status"`), `account`, `read_at_ms`, `census_days` and `census_read_at_ms` (`null`: no census), `follows_error` (why the follow file could not be read; `null` when read or missing), `untrusted_fields` (none), `trust` |
| `part` | `part` (in order: `off_track`, `waiting_on_you`, `not_released`), `count` (or `"unknown"`), `count_unknown` (`not_read`: `off_track` only, nothing followed was read; `no_census`; or `null`), `complete`, `floor` (`follow_file`, `held_out`, `search`, `not_known`), `as_of_ms` |
| `end` | `as_of_ms` (the oldest part's; `null` when not known), `line` |

## `gic watch pr <PR> --until <state>`

A stream, one record per line, flushed as they come: `meta`, a `state`
record each time something changes (no heartbeat), `end`. Exit 0: the
state came; 9: the PR closed or merged first; 10: `--timeout`. The
timeout covers connecting: when Git Console cannot connect in time (gh waits for
a locked keyring), the stream is only `end` (`timeout`, 0 polls).

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"watch pr"`), `account`, `read_at_ms`, `pr`, `until`, `interval_secs`, `timeout_secs`, `untrusted_fields`, `trust` |
| `state` | `at_ms`, `pr_state` (`open`, `closed`, `merged`), `head`, `checks` (`total`, `passed`, `failed`, `cancelled`, `running` (only check runs in progress, `IN_PROGRESS`; in older builds it counted every check that had not finished, so do not wait on `running > 0`: use `not_finished`), `queued` (check runs that wait to start: `QUEUED`, `WAITING`, `REQUESTED`, `PENDING`), `pending` (checks with no run status that have not finished: a pending or expected commit status), `not_finished` (`running + queued + pending`: every check that has not finished; `--until checks` waits until it is 0), `unknown`, `complete`, `waiting`: workflows that wait for a maintainer's approval, `null` when not known, and `not_done`: why `--until checks` has not come, empty when every check finished: `no_checks`, `running` (a check has not finished, as `not_finished` counts), `check_state_not_known`, `checks_not_all_read`, `workflows_waiting_approval`, `workflows_waiting_not_known`, `required_checks_missing`, `required_checks_pending`, `required_checks_not_known`), `failed_checks` (at most 10 names), `verdict` (as `pr status`), `newest_review_ms`, `newest_comment`, `trust` |
| `end` | `until`, `outcome` (`reached`, `pr_closed`, `pr_merged`, `timeout`), `polls`, `elapsed_ms` |

## `gic watch mine [--after CURSOR] [--interval SECS] [--timeout SECS]`

The news of every change the user follows, as it comes: one record per
line whatever `--json` says, flushed. It ends at `--timeout` (28800 s by
default, exit 10), at Ctrl-C (exit 130), with exit 0 when nobody reads its
output, or with an error. It reads GitHub at most once a minute, only when
no other Git Console does.

| Record | Fields |
|---|---|
| `meta` | `schema`, `command` (`"watch mine"`), `account`, `read_at_ms`, `cursor` (where it starts, for `--after`; `null`: no change log yet), `following` (`{mine, chosen_prs, issues, held_out}`: followed and not ended; `held_out`: past the limit of 500, no news of them comes; `null`: not known), `follows_error` (as in `next --following`: no news comes until the file can be read), `interval_secs`, `quiet_interval_secs` (after an hour with no news), `timeout_secs`, `budget` (`{points_per_hour_cap, points_per_hour_estimate, open_prs, mine_interval_secs, syncs_per_hour, quiet_syncs_per_hour, details_per_hour}`: the most it asks in an hour; the cap is 1,000 of GitHub's 5,000 points; with more `open_prs` it searches less often, each `mine_interval_secs`; `open_prs` `null`: not counted yet; reads of what landed come on top), `untrusted_fields`, `trust` |
| `change` | One new event, once: the fields of `change` in `next --following` |
| `state` | `at_ms`, `state` (`github`: it reads GitHub; `cache`: another Git Console read last, and well, it reads the cache; `details_failing`: the details of some PRs keep failing, so `ready`, `queued` and `left_queue` can be missing; `repos_failing`; `follow_file`; `host_error`; `offline`; `rate_limited`), `until_ms` (with `rate_limited`), `repos_failing` and `details_failing` (how many, with that state), `follows_error`, `mine_read_ms` and `world_read_ms` (the last good reads of the user's PRs and of a repo, by any Git Console; `null`: none yet). Printed after the first look, then only when `state` changes or a later rate limit holds; before `meta` while Git Console cannot connect. The loop goes on in each |
| `end` | `outcome` (`timeout`, `interrupted`, or `error` with the error line on stderr), `count` (the `change` records), `syncs` (the reads of GitHub it started), `elapsed_ms`, `next` (the cursor to go on from, also after `error`; `null`: no log, or the cursor is gone) |
