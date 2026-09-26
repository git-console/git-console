# Agent interface and narrow-width UI

Date: 2026-09-26. For NEX-62 (agent output, cursor, skill) and NEX-55
(PR view and header). Evidence: **H** primary source, docs or code read;
**M** secondary; **L** not checked. The founder's answers for NEX-55 are in
section 3; the NEX-62 decisions are still open (section 2).

## 1. Agent-facing output (NEX-62)

- **Patterns.** CLIs that keep a history give an opaque resume token and a
  limited history, and fail loudly when a token is too old: kubectl watch
  answers 410 Gone and the client lists again; Stripe events keep 30 days
  with object-ID cursors. Delivery is at least once; clients dedupe on a
  stable ID. **H**
- **Output.** Results go to stdout, messages to stderr, one exit status per
  failure kind (clig.dev). gh prints one JSON array for lists and exits 4 on
  auth. NDJSON is one JSON value per line (jsonlines.org). **H**
- **A stream needs a trailer.** NDJSON has no closing bracket; a cut stream
  looks complete unless the last record says "end". **H**
- **Skills.** The Agent Skills spec (agentskills.io): `skill-name/SKILL.md`
  with `name` and `description` frontmatter, a body under about 5,000
  tokens, and `references/` loaded on demand. Claude Code reads
  `.claude/skills/`; Codex reads `.agents/skills/`; `gh skill install
  OWNER/REPO` and `npx skills add` find `skills/*/SKILL.md`. **H**
- **What helps agents** (Anthropic, "Writing tools for agents"): filters and
  limits with sensible defaults, meaningful names, and errors that say what
  to do next. **H**
- **Untrusted text.** OWASP LLM01: "segregate and identify external
  content". The GitHub MCP server strips invisible and bidi characters. No
  standard marker exists; ngt must define and document its own. **H**

## 2. Proposal for NEX-62 (decided 2026-09-26; built, see `docs/specs/cli.md`)

Founder decisions: cache only with `--sync`; the agent holds the cursor;
`landed` is a snapshot; `--ndjson` and `--json`; `cursor_gone` exits 7;
`meta.untrusted_fields` names host text; the skill is `skills/ngt/SKILL.md`.
Built with one change: a cursor from another (rebuilt) cache is
`cursor_gone`, not `cursor_invalid`, because the fix is the same (list
again) and it is not the agent's mistake.

- Records, one per line, each with `type`: `meta` (schema version,
  account, freshness, failing repos, `untrusted_fields`), `event`, `landed`,
  `branch` ("is main green"), and `end` (count and `next` cursor). Unknown
  is always the string `unknown`.
- Cursor `v1.<cache_id>.<seq>` on the insertion sequence (NEX-66 built
  `events.seq` and `meta.cache_id`). Another cache or a malformed cursor:
  `cursor_invalid` (usage). A cursor older than retention: `cursor_gone`,
  with its own exit status.
- `landed` is a snapshot in v1: CI and PR fields change after the row is
  written, so an insertion cursor would miss the changes.
- `skills/ngt/SKILL.md` in the repo, with a schema reference.
- Open decisions: sync first or cache only; agent-held or named cursors;
  snapshot or change feed for `landed`; NDJSON only or also JSON; the exit
  status for `cursor_gone`; how to mark untrusted fields; where the skill is
  published.

## 3. Narrow widths, comments, legend, glyphs (NEX-55, done)

- **Key hints.** lazygit writes `| …` when keys do not fit; gitui wraps and
  shows `more`; Codex has a fixed fallback order; k9s clips silently. **H**
  Founder: keys get the room first; the crumb and the account give way;
  `<?> help +N` counts hidden keys.
- **Comments.** gh-dash and octo.nvim show whole comments; Codex shows
  `… +N lines`. **H** Founder: the chosen thread whole, others first line
  plus `+N lines`.
- **Legend.** htop's F1 help starts with a legend; gh-dash #44 (open since
  2021) asks for one. **H** Founder: a Symbols section in `?`.
- **Glyphs.** `▶ ● ○ – ↓ … ─ ·` are East Asian Ambiguous; CJK terminals
  draw them two cells wide. Guessing from the locale breaks things (k9s
  #1091). **H** Founder: the unicode set uses `› ◉ ◦ - ▾ ⋯`; box drawing
  stays.
- **Head.** `gh pr view` shows no SHA; octo.nvim shows `[Commit: …]` on
  threads. **H** ngt shows `head <12 chars>`, as the write confirmation.

## Sources

kubernetes.io api-concepts; docs.stripe.com/api/events/list;
cli.github.com/manual/gh_help_formatting and gh_help_exit-codes; clig.dev;
jsonlines.org; agentskills.io/specification; code.claude.com/docs/en/skills;
anthropic.com/engineering/writing-tools-for-agents;
genai.owasp.org/llmrisk/llm01-prompt-injection; github-mcp-server
`pkg/sanitize`; sqlite.org/autoinc.html; lazygit `options_map.go`; gitui
`cmdbar.rs`; codex `footer.rs` and `exec_cell/render.rs`; k9s #1091;
gh-dash #44 and `prview`; octo.nvim `writers.lua`; htop `Action.c`.
