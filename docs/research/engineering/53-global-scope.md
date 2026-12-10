# Global scope: one filter for every view

Date: 2026-11-08. Founder request ("global filters"): a user who
collaborates on many repos cares about only a few. Today `/` and `f`
filter one view, and the filter is lost when the user goes to another
view. Baseline: `a3351d5b`. Issues: NEX-320 (the scope), NEX-269 (exact
repo names, part 1). The mockup the founder chose from is in
`53-mockups/scope.html`.

## What ngt has today

- Each view holds its own `/` filter (`FilterLine` in the list,
  activity, landed, `:next` and `:ci`). The PR list keeps its filter
  because it is the root of the stack; no filter goes to another view.
  Only Ctrl-D (hide drafts) is saved.
- One grammar for every list (`crates/core/src/filter.rs`): terms are
  ANDed, `-` excludes, `|` is OR, and a value ngt does not know fails a
  term and its negation.
- "My world" (`world_repos`, `cache/read.rs`) decides which repos every
  feed reads and syncs. The feeds already take it as a JSON list of repo
  IDs in SQL, so their counts, the heatmap and landed's summary are
  computed over that list.
- Nothing excludes a repo, an org or a bot across views.
  `[changes] repos` only adds repos.
- `repo:` matched a part of a name: `repo:org/api` also kept
  `org/api-gateway`, in `/`, in the `f` picker's counts, in `@repo` and
  in `:search` (NEX-269).

## How other tools do it

| Tool | Global layer | Local layer | Notes |
|---|---|---|---|
| k9s | Namespace: `:ns`, `0` all, `1`-`9` favourites, kept per context, in every table title (`pods(ns)`) | `/` per view, reset on Esc | Made `/` sticky once; users asked to undo it: drill-down views came up empty ([#336](https://github.com/derailed/k9s/issues/336)). Multi-namespace scope: 45 votes ([#1679](https://github.com/derailed/k9s/issues/1679)) |
| Kibana | A filter pill "pinned across all apps" | Unpinned pills stay in one app | Each pill: include, exclude, disable for now, delete ([docs](https://www.elastic.co/guide/en/kibana/7.5/field-filter.html)) |
| Graphite inbox | "Default repositories": PRs outside do not show | Sections override the set | [docs](https://graphite.com/docs/use-pr-inbox.md) |
| GitKraken Launchpad | Workspace drop-down; "None" means all | View filters, pin, snooze | [docs](https://help.gitkraken.com/gitkraken-desktop/gitkraken-launchpad/) |
| Gitify | Include and exclude tokens per field (`org:`, `repo:`, `author:`), bot or user; saved | none | An exclude always wins (bug [#1848](https://github.com/gitify-app/gitify/issues/1848)). Filter icon turns primary; empty state says "No new filtered notifications" |
| gh-dash | Smart filtering: `repo:` of the current clone in every section; `t` toggles | `/` edits are not kept | No global exclude list |
| GitHub inbox | Custom filters, at most 15 | none | Cannot exclude: `-repo:` is "not supported" ([docs](https://docs.github.com/en/subscriptions-and-notifications/reference/inbox-filters)) |
| Sentry | Project, environment and date are kept between pages | per page | Removed its "lock" button as cumbersome (2023) |

## What users ask for

Demand comes from GitHub's own community, where the gap is largest:

- Mute bot noise: 358 votes ([#5793](https://github.com/orgs/community/discussions/5793)).
- Exclude archived repos: 236 votes ([#8591](https://github.com/orgs/community/discussions/8591)).
- A filter that resets on refresh: 232 votes ([#51751](https://github.com/orgs/community/discussions/51751)).
- Work and personal apart: 47 votes ([#5601](https://github.com/orgs/community/discussions/5601)); hide the employer's org: 12 votes ([#135682](https://github.com/orgs/community/discussions/135682)).
- Exclude one noisy repo from the dashboard: "a repository that gets hundreds of PRs everyday … I want to exclude that repository" ([#177902](https://github.com/orgs/community/discussions/177902#discussioncomment-14815352)).
- Filter out Renovate and Dependabot PRs: 22 votes ([#5491](https://github.com/orgs/community/discussions/5491)).

The common workaround is to unwatch everything and watch about six
repos again ([Cloke, 2023](https://patrick.cloke.us/posts/2023/10/06/handling-github-notifications/)).
No usable Reddit threads were found.

## Lessons

1. Two layers, joined with AND: a global scope that is kept, and the
   view's `/` filter that stays local. Do not make `/` sticky.
2. Include and exclude per field; an exclude always wins.
3. Named scopes switch work and personal; one typed scope covers "this
   noisy repo, for now".
4. Always show the scope. The worst failure is "I forgot my filter and
   thought there was nothing". No tool we studied counts the hidden
   rows; for ngt that count is the honest form of "show what you do not
   show".
5. Excluded is not silenced: say what waits on the user outside the
   scope (Slack lets mentions through a muted channel).
6. Match names exactly and fail visibly: a hide list that read a bad
   setting as "empty" showed hidden repos in a closed t3code PR
   ([#21601](https://github.com/pingdotgg/t3code/pull/21601)).

## Decisions (founder, 2026-11-08)

- **Show only.** The scope hides rows; sync does not change. Switching
  is instant and never shows stale data.
- **Named and typed.** `[[scopes]] name, filter` in `config.toml`; in
  the TUI, pick one, turn it off, or type one. The active scope is kept
  per account, as Ctrl-D is.
- **The whole TUI.** Lists, `:next`, activity, landed, `:ci`, search,
  overlap, the main-red badge and alerts. An explicit ask outside the
  scope wins and says `outside scope`: `--repo`, `@repo`, a PR opened
  by number. The CLI and MCP ignore the TUI's scope.
- **Exact names** (NEX-269): a full `owner/name` and `org:` match
  whole; `repo:api` and `repo:org/` still match a part.
- **Look** (from the mockup): the badge goes on the top line after
  `ngt` (`ngt · scope work · next`), before the breadcrumb. `S` opens
  the picker. A faint line under the rows, the `showing` fact and the
  empty state say how many rows are outside the scope.

## Plan

1. NEX-269: exact repo and org names (#475).
2. Repos and orgs: config, `S` and `:scope`, the badge, every view, and
   the counts outside the scope. Feeds narrow their repo ID list in
   core, so counts follow the scope. Done in two steps: the list,
   `:next` and the picker (#475, #481), then activity, landed, `:ci`,
   `:overlap`, the red badge and the alerts, read in the session under
   its copy of the scope (2026-11-09).
3. People and bots (`@`, `author:`, `actor:`, `author-kind:`): done
   2026-11-25. The feeds filter by SQL beside the world's repo list, so
   counts and the heatmap follow; a red main follows the repos alone
   (founder, 2026-11-24).
4. Labels, where a view has them: done 2026-12-10. The table of views is
   in `docs/specs/config.md` (`[[scopes]]`). Not done: labels of landed
   PRs and of their commits in search, which need a read or a stored
   field, and any scope in Shipped.

## The picker (2026-11-09)

How other tools let a user write and change a filter that is kept, and
what ngt's `S` takes from them.

- **Exclude syntax splits by kind of tool.** Web and query tools use
  `-` (GitHub `-repo:`, Gmail, Datadog); terminal pickers use `!`
  (fzf, Telescope, Helix, k9s's `/!`, Sentry). ngt is a terminal tool
  for GitHub: it takes both and keeps `-`.
  ([fzf](https://junegunn.github.io/fzf/search-syntax/),
  [GitHub](https://docs.github.com/en/search-github/getting-started-with-searching-on-github/understanding-the-search-syntax))
- **Shows add up, a hide wins.** Gitify ORs its include tokens and an
  exclude always wins (`passes && !excludeTokens.some(...)`), as ngt
  does. Space means AND in fzf and GitHub search, so the picker spells
  the rule out in words (`only acme/*, cli/cli · hide acme/dotfiles`)
  and counts each line as it is typed.
  ([Gitify filter.ts](https://github.com/gitify-app/gitify/blob/main/src/renderer/utils/notifications/filters/filter.ts))
- **Counts beside values** (Datadog facets) and **suggestions on an
  empty field** (Gitify, GitHub code search): every row of `S` counts
  what it would show and hide, and with nothing typed it lists the
  scopes, the recent ones and the PR's repo.
- **Silent empty results are the top complaint.** VS Code's excludes
  are "not visualized" and hide results
  ([#48090](https://github.com/Microsoft/vscode/issues/48090)); Kibana
  pinned filters show "No results found" where they do not fit. Sentry
  and GitHub's filter bar warn about a value that matches nothing. ngt
  says which word names no repo you know, offers the nearest names for a
  typo, and one word that is neither a scope nor an org is refused.
- **Off without losing it.** gh-dash's `t`, Kibana's "Temporarily
  disable" and VS Code's exclude toggle keep a filter while it is off.
  ngt keeps the last five typed scopes per account, lists `none` first
  and the scopes under it, and says how to bring a scope back when it
  goes off.
- **Pasted input.** gh takes `OWNER/REPO` or a URL; Gitify matches in
  any case. A scope takes a link (with or without `https://`), `@`,
  `#7` and `.git`, and keeps the plain `owner/name`.

Not taken yet: a key on a row that flips show and hide (Kibana's pills,
Gitify's green and red tokens), and one key in every view that turns
the scope off and on (gh-dash `t`).
