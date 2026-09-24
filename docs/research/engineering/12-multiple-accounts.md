# Several accounts: product, user and market research

Date: 2026-09-24. For NEX-10. [E] evidence with a URL, [I] inference.
Reaction counts from the GitHub API on the same date.

## 1. How tools handle several accounts

- **gh** [E]: several accounts since v2.40; `gh auth switch` changes one global active account per host; `gh auth token --user X` returns any logged-in account's token without switching. Auto-switch by directory is out of scope. https://github.com/cli/cli/blob/trunk/docs/multiple-accounts.md
- **GitHub Desktop** [E]: one github.com account plus one Enterprise account. https://github.com/desktop/desktop/issues/21365
- **VS Code** [E]: several signed-in GitHub accounts with a per-extension preference; the PR extension still uses one account per workspace and has wrong-account bugs. https://github.com/microsoft/vscode-pull-request-github/issues/5159
- **JetBrains** [E]: several accounts, a default per project. **GitKraken** [E]: paid "profiles" switched from the command palette. https://help.gitkraken.com/gitkraken-desktop/profiles/
- **gh-dash** [E]: uses gh's first account for the host; users cannot choose (#590); a multi-host single view is requested (#737, 0 👍).
- **k9s** [E], the closest analogy: one context at a time (`:ctx`, `--context`); "all" exists only for namespaces inside one context; header shows context and user; skin and read-only mode per context. A request to combine clusters in one view was closed as not planned (#2730, 6 👍). https://k9scli.io/topics/commands/ , https://github.com/derailed/k9s/issues/2730
- **Gitify** [E], the only real unified view found: multi-account, multi-forge notifications, **grouped by account** with a forced account header and per-account errors. https://github.com/gitify-app/gitify/blob/main/src/renderer/routes/Notifications.tsx
- **GitHub web and Mobile** [E]: account switcher; web support was added for "EMU + personal" users. https://github.blog/changelog/2023-11-03-multi-account-support-on-github-com/
- **Slack, Linear** [E]: switch between workspaces. **Email**: Apple Mail and Thunderbird offer a unified inbox; Superhuman and aerc switch instead.

Pattern [I]: developer tools use one active account and a fast switch. Unified views exist mainly in notification tools and email, and even there they are grouped by account.

## 2. What users want

| Demand | Evidence | 👍 |
|---|---|---|
| Switch, use the right account | gh #326 multiple account credentials | 355 |
| | GitHub Desktop #3707 | 983 |
| | Copilot and VS Code multiple accounts (discussion 58082) | 234 |
| | gh #12459 auto-switch by git config | 33 |
| | gh #13768 multi-account with concurrent agents | 11 |
| | gh-dash #285 GHE, #590 select user | 10, 3 |
| See everything at once | Octobox #250 | 10 |
| | Gitify #365 | 2 |
| | gh-dash #737 multi-host view | 0 |
| | k9s #2730 combined clusters (not planned) | 6 |

- [I] Switching demand is about 50–100 times larger than unified-view demand.
- [E] The strongest pain is the wrong account used silently (VS Code #5159; gh #12145 "accidental operations under the wrong account").
- [E] A community gh PR added `--account user@host` and `GH_ACCOUNT` (closed for process reasons, #12853).

## 3. Market facts

- [E] GitHub recommends one personal account and warns that two accounts on one workstation "can increase the chance of mistakenly leaking internal code to the public". https://docs.github.com/en/account-and-profile/concepts/account-management
- [E] Enterprise Managed Users force a second account: managed users can only contribute inside their enterprise, so OSS work needs a personal account. https://docs.github.com/en/enterprise-cloud@latest/admin/managing-iam/understanding-iam-for-enterprises/abilities-and-restrictions-of-managed-user-accounts
- [E] GHE.com data residency (EU, Australia, US, Japan) always uses EMU on a separate `<sub>.ghe.com` host.
- [E] Stack Overflow 2025: GitHub 81.1 %, GitLab 35.6 % of respondents. https://survey.stackoverflow.co/2025/technology
- EMU adoption numbers and the share of developers with several GitHub accounts: no public data found.
- [I] Most likely to have several accounts: OSS maintainers with a job (EMU plus personal), then tech leads and platform engineers (GHES or GHE.com plus github.com), then parallel-agent developers (bot accounts).

## 4. Security

- [E] A token must be authorized per SAML SSO organization, so one account can see different data depending on its token. https://docs.github.com/en/enterprise-cloud@latest/authentication/authenticating-with-saml-single-sign-on/authorizing-a-personal-access-token-for-use-with-saml-single-sign-on
- [E] Lethal trifecta: private data plus untrusted content plus exfiltration. The GitHub MCP exploit read a malicious public issue and leaked private repos with the same token; mitigation is least privilege and narrow sessions. https://invariantlabs.ai/blog/mcp-github-vulnerability , https://thehackernews.com/2026/07/public-github-issue-could-trick-github.html
- [I] A cross-account view joins a personal account full of untrusted public text with a work account holding private data. The CLI and MCP must never combine them by default.
- [I] A merged screen leaks work titles in screen shares; tools that merge use account headers and colour (Gitify, k9s skins).

## 5. Technical implications

- [I] Per-account cache files stay the right base. A later unified view runs the same query per file and merges sorted lists (k-way merge on `updated_at_ms`). bm25 scores from separate FTS indexes are not comparable; merged search sorts by recency.
- [I] Stable IDs name the object, not the viewer. The same PR seen by two accounts is one object; IDs stay account-free. Results carry a separate `account` field.
- [E/I] `gh auth switch` changes the token for all later gh calls. If the TUI read gh's active account per request it would jump accounts mid-session. Pin the account at start and read its token with `gh auth token --user`.

## Conclusions

See ADR 0010 and `docs/specs/cache-schema.md` (account section).
