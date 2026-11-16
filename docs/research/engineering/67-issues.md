# Issues: competitors, triage and sync cost (NEX-420)

Date: 2026-11-16. Baseline: `4ca781d0`. Evidence: **H** primary source,
code, or a live API call today; **M** reputable secondary; **G** our
judgment. Live calls ran on public repos only (cli/cli, ratatui/ratatui,
astral-sh/uv). Two research agents wrote parts 1 and 2; the session that
merged this doc measured part 3 and spot-checked the rest. Acted on by NEX-420, ADR 0034 and `docs/specs/issues.md`.
Mockups: `67-mockups/issues.html`.

## Summary

- Other tools list issues: gh-dash (issue sections with assign, label,
  close), ghr, octo.nvim, and four small issue TUIs from 2026. **H**
- None shows an issue as a step of the change flow: the closing PR, the
  merge, CI on main, the release. GitHub's web sidebar shows only the
  release (since 2026-04-09), with no API. **H**
- No terminal tool computes a triage queue from who spoke last. Triage
  Party did it on the web in 2020. **H** for the tools checked.
- Issue lists are cheap: 50 rows with the Flow row's facts cost 2 points.
  **H**

## 2. Triage

### How the best do it

- **Triage Party** (Google, minikube): members by `authorAssociation`
  plus a fixed list; tags for who spoke after whom (`send`, `recv`,
  `recv-q`); the default daily rule is "no member comment, and the author
  spoke". Pages should be empty when done. **H**
- **Linear Triage:** `1` accept, `2` decline, `3` duplicate, `H` snooze
  until a time or new activity, whichever comes first. **H**
- **Octobox:** "archived until new activity" is the core state; bulk
  actions on marked rows. **H**
- **Kubernetes:** `needs-triage` on every new issue; `/triage accepted`
  removes it; `needs-information` closes after 20 days without an
  answer. 814 of 1,873 open issues carry `needs-triage`. **H**
- **Rust, VS Code, Neovim:** an intake label (`needs-triage`,
  `triage-needed`), a "needs info" label that a bot removes when the
  author answers (Neovim) or that closes the issue after 7 days (VS
  Code). **H**
- **GitHub (2026):** duplicate hints in the new-issue form, saved views,
  agent suggestions with a confidence (`pendingSuggestions`,
  `has:suggestions`), and limits on who may open issues
  (`issueCreationPolicy`). **H**
- **Stale bots** close more and lose contributors (Khatoonabadi et al.,
  TOSEM 2024). **M** ngt never closes by age.

### Maintainer pain

- About 60% of maintainers quit or thought of quitting (Tidelift 2024).
  **M**
- On projects with more than 50 contributors, close to a third of
  incoming changes are low quality or AI-made (Linux Foundation, 2026).
  **M**
- curl ended its bug bounty (2026-01-31); tldraw closes outside PRs
  (#7695); Ghostty limits issues to collaborators. **H**

### What the API gives

- `authorAssociation` on the issue and each comment; `author.__typename`
  tells a bot. A private org member can show as `CONTRIBUTOR` or `NONE`
  (**G**, not checked live): the config takes a maintainer list.
- `viewerPermission` (`TRIAGE` and up) per repo; `viewerCanLabel`,
  `viewerCanClose` and more per issue.
- Writes: `closeIssue(stateReason, duplicateIssueId)`,
  `minimizeComment(LOW_QUALITY | SPAM | …)`, `lockLockable`,
  `transferIssue`, label and assignee mutations. Saved replies:
  `viewer.savedReplies`. Similar issues: `ISSUE_HYBRID` search, 1 point.
  **H**

## 3. Measurements (live, 2026-11-16)

Search pages of 50 issues on cli/cli, median of 3 runs. **H**

| Query | Bytes | Time | Cost |
| --- | --- | --- | --- |
| list facts (labels, assignees, type, counts, sub-issue and dependency summaries) | 41,021 | 1,865 ms | 1 |
| + closing PRs, no CI rollup | 46,736 | 3,743 ms | 2 |
| + closing PRs with CI rollup and review | 47,256 | 3,298 ms | 2 |
| + the last close event and its closer | 53,578 | 3,708 ms | 2 |
| triage: last 10 comments with association | 28,900 | 1,618 ms | 2 |

How 50 issues closed as done on cli/cli were closed: 38 by hand with no
linked PR, 10 by a linked PR, 2 by hand while a PR was linked. No commit
closed any. So a closed issue usually has no fix PR, and the view must
say how it closed. **H**

Triage signals on the newest 50 open issues. **H**

| Repo | No human member reply | No label |
| --- | --- | --- |
| cli/cli | 42 | 0 |
| astral-sh/uv | 34 | 12 |
| ratatui/ratatui | 9 | 11 |

Labels do not find untriaged issues: templates and bots set them. On
cli/cli, 26 of the 50 have only bot replies.

## 4. Open

- Whether an issue transfer keeps the node ID: GitHub's docs do not say.
  One transfer in the sandbox repo settles it (ADR 0034).
- What `MODERATE` permission allows.
- Whether a private org member's comments show as `MEMBER` to other
  members.

## Sources

gh-dash: gh-dash.dev docs; github.com/dlvhdr/gh-dash issues #689, #717,
#915, #961, #968. ghr: github.com/chenyukang/ghr (README, `src/snapshot.rs`,
`src/app.rs`, `src/github_api.rs`, issues #57, #61, #77), its
`stargazers/history`, crates.io `ghr-cli`. octo.nvim, gh CLI v2.94.0
changelog, ghui, gitv, glab-tui READMEs. Triage: github.com/google/triage-party
(docs/config.md), linear.app/docs/triage, github.com/octobox/octobox,
kubernetes/community `issue-triage.md`, rust-lang/rust `triagebot.toml`,
microsoft/vscode wiki "Issues Triaging", neovim `.github/workflows/response.yml`,
actions/stale, arXiv 2305.18150. GitHub changelog: 2025-04-09 (issues GA),
2025-08-21 (dependencies), 2026-04-09 (release in the issue sidebar),
2026-06-18 (duplicate detection), 2026-07-23 (agent automation controls),
2026-02-13 (PR access settings). Pain: tldraw #7695, Ghostty AI_POLICY.md,
Linux Foundation 2026 survey (Help Net Security, 2026-10-26), Tidelift
2024 (secondary). GraphQL schema introspection, 2026-11-16.
