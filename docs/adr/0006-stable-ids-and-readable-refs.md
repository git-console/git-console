# 0006. Stable IDs plus readable references

Date: 2026-09-24
Status: Accepted

## Context
The CLI and MCP server expose IDs that agents store and pass back. Those IDs
freeze at 1.0. Humans think in `owner/repo#123`, which changes when a repo is
renamed or transferred, and can be reused by another repo later.

## Decision
- Every object has one frozen `id`: `<type>:<host>:<repo_db_id>:<number>`,
  for example `pr:gh:20580498:1234`. GitHub Enterprise uses `gh@<hostname>`.
- Every object also has a readable `ref` (`owner/repo#1234`, or
  `group/sub/proj!42` on GitLab) and a `url`. `ref` is for display and input;
  it is documented as not stable.
- The TUI shows `ref`, never `id`, in lists. JSON and MCP output carry both.
- One parser serves the TUI command bar, the CLI and MCP. It accepts `id`,
  host URLs, full refs, and short refs only with a repo context. It never
  guesses a branch name.
- A stale ref resolves through a rename history and the host's redirect,
  with a `ref_renamed` warning. A reused name is an error that lists both
  candidates. Writes always echo the resolved `id` and `ref`.

## Why
- Linear, Jira, GitHub, GitLab and Kubernetes all store one stable key and
  show a human key that is valid only at a point in time.
- Anthropic's tool-design guidance and a third-party benchmark show agents
  make fewer errors with readable identifiers than opaque ones.
- A runtime check on a transferred GitHub repo showed that the repo database
  ID and the PR number both survive transfer, so `repo_db_id:number` is as
  stable as the PR database ID and needs no lookup to call the API.
- Typed prefixes let us reject malformed or hallucinated IDs locally.

Details: `docs/research/engineering/06-human-readable-ids.md`.

## Consequences
- `repos` keeps a name history so old refs keep resolving.
- JSON field names `id`, `ref`, `url`, `host`, `repo`, `number` are frozen at 1.0.
- GitLab: whether `iid` survives a project transfer is unverified. Check
  before the GitLab provider freezes its ID form.
