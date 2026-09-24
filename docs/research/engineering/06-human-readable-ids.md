# Human-readable references next to stable IDs

Date: 2026-09-24. For NEX-10. Follows `01-schema-and-stable-ids.md`.

Question from the founder: should we show and accept readable references such
as `owner/repo#123`, instead of or next to the opaque stable ID?

## 1. How dual-audience tools handle IDs

- **gh**: `gh pr view [<number> | <url> | <branch>]`; `--repo [HOST/]OWNER/REPO`. The finder strips a leading `#`, parses PR URLs, and treats anything else as a branch. Runtime check with gh 2.100.0: `gh pr view GoogleCloudPlatform/kubernetes#1` fails as a branch lookup. gh does not accept `owner/repo#N` as an argument.
  https://cli.github.com/manual/gh_pr_view , https://raw.githubusercontent.com/cli/cli/trunk/pkg/cmd/pr/shared/finder.go
- **glab**: `glab mr view [<id | branch>]`. Tries the MR URL first (with host), then an integer with optional `!`. `group/project!42` is not accepted as an argument (inferred from code).
  https://gitlab.com/gitlab-org/cli/-/raw/main/docs/source/mr/view.md
- **Linear**: API `issue(id:)` takes the UUID or `BLA-123`. Moving an issue to another team makes a new key; old URLs redirect and old keys stay searchable.
  https://linear.app/developers/graphql , https://linear.app/docs/editing-issues
- **Jira**: after a key change, old keys work in JQL and REST, and the old key cannot be reused. Redirects depend on a `moved_issue_key` table that third-party move apps can break.
  https://confluence.atlassian.com/adminjiraserver/editing-a-project-key-938847080.html
- **Stripe**: opaque typed IDs (`pi_…`); "adding a prefix makes the ID human readable". https://dev.to/stripe/designing-apis-for-humans-object-ids-3o5a
- **Kubernetes**: names are unique "at a time" and can be reused after delete; UIDs are unique for the cluster's lifetime. https://kubernetes.io/docs/concepts/overview/working-with-objects/names/
- **jj**: change IDs stay stable across rewrites; `jj log` shows the shortest unique prefix. **git**: short SHAs are unique now, not forever. **Docker**: long ID, short ID or name.

Pattern: every tool stores one stable key and accepts one or more human forms. The human form is only valid at a point in time.

## 2. Renames and transfers

- GitHub rename and transfer: all links redirect, no documented expiry, until someone creates a repo at the old name. Then the redirect is deleted.
  https://docs.github.com/en/repositories/creating-and-managing-repositories/renaming-a-repository , https://docs.github.com/en/repositories/creating-and-managing-repositories/transferring-a-repository
- Runtime check on `GoogleCloudPlatform/kubernetes` (transferred years ago): REST returns `301` to `/repositories/20580498`; `/pulls/1` redirects to `/repositories/20580498/pulls/1`; GraphQL silently resolves to `kubernetes/kubernetes`. **The repo database ID and the PR number survive a transfer.**
- Risk: once the old name is reused, an old `owner/repo#123` points at a different repo without warning.
- GitLab: redirects last until the old path is claimed; the API returns 301 to `/api/v4/projects/<id>` for GET only. `iid` survival across project transfer: UNVERIFIED.
  https://docs.gitlab.com/user/project/repository/

## 3. Agent-usability guidance

- Anthropic, "Writing effective tools for agents": "merely resolving arbitrary alphanumeric UUIDs to more semantically meaningful and interpretable language (or even a 0-indexed ID scheme) significantly improves Claude's precision in retrieval tasks by reducing hallucinations." Agents may still need technical identifiers "to trigger downstream tool calls".
  https://www.anthropic.com/engineering/writing-tools-for-agents
- BoundaryML benchmark: raw UUIDs averaged 48.5 errors, integers 5.5. https://boundaryml.com/blog/uuid-swap
- Arcjet: typed ID prefixes are validated locally before any API call, which catches hallucinated IDs. https://blog.arcjet.com/designing-a-cli-for-ai-agents/
- Hugging Face `hf`: agent mode prints full IDs, nothing truncated. https://huggingface.co/blog/hf-cli-for-agents
- MCP resources carry a `uri`, a `name` and an optional human `title`. https://modelcontextprotocol.io/specification/2025-11-25/server/resources

## 4. Parsing

- Reference forms users already paste: GitHub `#26`, `OWNER/REPO#26`, URL; GitLab `!123`, `namespace/project!123`, URL.
  https://docs.github.com/en/get-started/writing-on-github/working-with-advanced-formatting/autolinked-references-and-urls , https://docs.gitlab.com/user/markdown/
- GitLab subgroups have any depth; the `!` sigil ends the path.
- A bare `123` needs a repo context (cwd remote or `--repo`).

## Conclusions

1. One frozen identity: `id = pr:gh:<repo_db_id>:<number>` (GitHub Enterprise: `pr:gh@<host>:…`). Using the PR number instead of the PR database ID is equally stable (runtime check above), maps directly to `/repositories/:id/pulls/:number` with no lookup, and is partly readable. This refines conclusion 1 of `01-schema-and-stable-ids.md`.
2. Readable references everywhere, in addition to `id`:
   - TUI lists show `#123` inside a repo and `owner/repo#123` across repos; never the opaque `id`. The detail footer shows `id` for copying.
   - CLI human mode prints `ref` and title.
   - CLI JSON and MCP print `id`, `ref`, `url`, `host`, `repo { id, full_name }`, `number`. `ref` is documented as "current display reference, not stable". Agent docs say: store `id`, show `ref`.
3. One input parser for TUI `:`, CLI and MCP, tried in order: typed `pr:` ID (prefix validated locally); URL on a known host; `[host/]owner/repo#N` or `[host/]group/…/proj!N`; `#N`, `!N` or `N` only with a repo context. Anything else is exit 2 with `code: "ref_ambiguous"`. Never guess a branch name.
4. Stale ref after rename: resolve from cache, then a `repo_names` history table, then ask the host (301 gives the repo ID). On success, continue and emit a `ref_renamed` warning. If the old name now belongs to another repo, exit 4 with `ref_reused` and list both candidates.
5. Write commands echo the resolved `id` and `ref` in the dry-run and confirm envelope, so a reused name can never target the wrong repo silently.
