# 0028. rmcp for the MCP server (`ngt mcp`)

Date: 2026-10-06
Status: Accepted 2026-10-06. The founder chose rmcp, stdio only, no
macros, read-only by default, in NEX-174 (2026-10-05); this ADR records
the vetting.

## Context
NEX-164 (2026-10-05) decided that a small MCP server over the same core
follows the CLI work soon. Agents in Claude Code, Codex, Copilot and
Cursor then read ngt's records without a shell. The server must:

- speak MCP over stdio only (no HTTP: DNS rebinding, CVE-2025-49596);
- keep stdout for JSON-RPC alone, and logs in ngt's log file;
- run the code the CLI runs, one tool per command, with no second
  implementation;
- follow the protocol as it changes: three revisions in 2025 and the
  stateless revision 2026-07-28, which drops the `initialize` handshake.

## Decision
Depend on `rmcp` 3.5.0 in `crates/mcp`, with
`default-features = false, features = ["server", "transport-io"]`. No
`macros` (no `#[tool]` proc macros, no `pastey`), no HTTP transport, no
client, no auth.

- `crates/mcp` implements `ServerHandler` by hand: `get_info`,
  `list_tools`, `call_tool`. The tool list is a static table
  (`TOOLS`): names, one- or two-sentence descriptions, input schemas
  that mirror the CLI flags, and output schemas trimmed from
  `records::json_schema` (founder decision: the top-level shape and key
  fields; the full schema is `ngt schema`).
- A tool call builds the CLI's command line (`--flag=value`, values
  after `--`), parses it with the CLI's own `Cli`, and runs it through
  `ngt_cli::run` with `--json`. No argument can become `--confirm` or
  `--body-file`; a parsed line that holds either is refused before it
  runs.
- `serverInfo` is `ngt` and ngt's version, not rmcp's default (the
  crate name `rmcp`).
- The binary caps the `rmcp` log target at `info`, whatever `NGT_LOG`
  says: rmcp logs every request and whole tool results at `debug`, and
  results hold host text (ADR 0008: host text never reaches the log).
  (Superseded 2026-10-23: the target is off; see the last note.)

What it adds to `Cargo.lock`:

| Crate | Version | Licence | Why |
|---|---|---|---|
| rmcp | 3.5.0 | see below | the SDK |
| chrono | 0.4.45 | MIT OR Apache-2.0 | rmcp's model types (`now`, `serde`) |
| uuid | 1.27.0 | Apache-2.0 OR MIT | `server` feature (task IDs) |
| tracing-attributes | 0.1.31 | MIT | rmcp turns on tracing's default features |
| iana-time-zone | 0.1.65 | MIT OR Apache-2.0 | chrono's `now` (built on every target) |
| iana-time-zone-haiku | 0.1.2 | MIT OR Apache-2.0 | Haiku only |
| android_system_properties | 0.1.6 | MIT OR Apache-2.0 | Android only |
| windows-core, -implement, -interface | 0.62.2, 0.60.2, 0.59.3 | MIT OR Apache-2.0 | Windows only |

`schemars`, `serde`, `serde_json`, `thiserror`, `tokio`, `tokio-util`,
`futures`, `pin-project-lite` and `tracing` were already in the lock.
rmcp's `server` feature turns on schemars' `chrono04` feature.
cargo-deny passes (advisories, bans, licences, sources); cargo-shear
finds no unused dependency.

**Licence.** crates.io says Apache-2.0. The crate package holds no
licence file. The repository's `LICENSE` (tag `rmcp-v3.5.0`) says the
project moves from MIT to Apache-2.0: new contributions are Apache-2.0;
contributions of authors who did not agree to relicense stay MIT. It
holds both texts. So the code is under Apache-2.0 and MIT in parts. Both
are on the cargo-deny allow list; a release must ship both notices.

**MSRV.** rmcp 3.5.0 declares 1.88; uuid 1.27.0 declares 1.89. ngt pins
1.98.1.

**tracing.** rmcp asks for tracing with default features, which adds
`attributes` (`tracing-attributes`, the `#[instrument]` macro) to the
`std` that ngt already had. Checked with `cargo tree -e features -i
tracing`: no `log` feature, and rmcp installs no subscriber. ngt's only
subscriber writes to the log file, so the TUI still prints nothing to
stderr. The end-to-end test `mcp::a_client_lists_and_calls_the_tools`
checks that stderr stays empty and that stdout holds only JSON-RPC
lines.

**Build script.** rmcp has a `build.rs` that runs `git config
core.hooksPath .githooks` when the directory two levels above the crate
holds `.githooks` and `.git`. In the cargo registry that is
`~/.cargo/registry/src`, which holds neither; vendored at
`vendor/rmcp`, it would be our repository root, which has no
`.githooks`. It does nothing for us; vendor it with this in mind.

## Why
- rmcp is the official Rust SDK, in Tier 1 of the MCP SDK tiers (67 of
  67 server conformance tests). It supports the `initialize` handshake
  and the stateless revision 2026-07-28 in one server: clients of both
  kinds work without code in ngt.
- Without `macros` the tools stay plain data: the size gate, the golden
  `tools/list` and the additive-only gate read the same table that the
  server sends.

Alternatives:
- **Our own JSON-RPC over stdio.** About 700 lines for the handshake,
  version negotiation, `tools/list`, `tools/call`, cancellation and
  errors, and then every protocol revision by hand (four since
  2024-11-05, the last one stateless). The protocol code would be more
  of ngt than the tools.
- **rust-mcp-sdk, pmcp, turbomcp.** None of them is the official SDK,
  which the MCP project keeps in step with each spec revision and tests
  for conformance. Each puts a second party between the spec and ngt,
  for the same three requests.

## Consequences
- **Churn.** rmcp shipped three majors in 2026 (1.0.0 on 2026-03-03,
  2.0.0 on 2026-06-29, 3.0.0 on 2026-07-28) and 37 releases in the
  year. Expect a major upgrade each time the spec changes. Our surface is
  small (`ServerHandler`, `Tool`, `CallToolResult`, `serve`, `stdio`),
  and the end-to-end tests drive the real binary with raw JSON-RPC, so
  an upgrade shows its breaks in tests, not in clients.
- A tool's input or output may only grow: the golden `tools/list`
  (`crates/mcp/src/snapshots/ngt_mcp__tests__tools_list.snap`) and its
  gate refuse a removed tool, argument, field, type or value, and a new
  required argument. `tools/list` must stay under 12 KB (10,260 bytes
  with the eight tools of phase 1).
- Writes (`pr_write_send`, `--allow-writes`) are phase 2 of NEX-174.
  Read-only mode and `provider::Guarded` stay in force under the server,
  as under the CLI.

## Note 2026-10-07: writes (NEX-174 phase 2)
- `ngt mcp --allow-writes` adds `pr_write_send` (`destructiveHint:
  true`, `idempotentHint: false`, `openWorldHint: true`). It takes the
  arguments of `pr_write_plan` and a required `plan_id`, which becomes
  `--confirm <plan_id>`; the CLI's write code runs (ADR 0019). Only
  this tool's command line may hold `--confirm`, and it must; no tool's
  holds `--body-file`. Without the flag the tool is not listed and a
  call to it is a usage error.
- Read-only mode wins: the tool stays listed, and each call answers
  `read_only` before anything is read. We chose this over hiding the
  tool: an agent then reads why it cannot write.
- The `--allow-writes` form of `tools/list` has its own golden snapshot
  and a 14 KB cap (13,004 bytes); the default form keeps 12 KB.
- End-to-end tests run the debug binary against a fake GitHub on a
  loopback port (`NGT_DEBUG_GITHUB_URL`, which a release build
  ignores; `Client::for_local_test` refuses any other address).

## Note 2026-10-23: a tenth tool (NEX-207)
- `xray_pr` runs `ngt xray pr` (`pr`, `sync`). With it the default
  `tools/list` holds 12,544 bytes, over the 12 KB cap. The tool's text
  is short; most of its 1,170 bytes is the output schema that every
  tool carries. The cap is now 13 KB for the default form; the
  `--allow-writes` form keeps 14 KB (14,273 bytes now, so the next tool
  raises it too). A client loads the list into each
  conversation, so the cap still guards it: a new tool raises it only
  with its measured size here.

## Note 2026-10-23: rmcp 3.7.0, logs off, write results (NEX-209, NEX-210)
- rmcp is 3.7.0 (from 3.5.1). Its stdio reader drops an input line over
  16 MiB (`DEFAULT_MAX_LINE_LENGTH`, rust-sdk #1049) without an answer;
  before, a line grew the buffer without a limit (a 500 MB line: 2.6 GB
  RSS). No API change for ngt; the Linux build adds `libc`, already in
  the lock.
- Every `rmcp` log target is off, not capped at `info`: rmcp logs
  cancellation reasons and metadata (client text) at `info`. rmcp's
  start error quotes the client's first message, so ngt logs fixed
  words for it (`start_error`).
- A send's result is never refused for its size. A write's `body` over
  `BODY_MAX_BYTES` (56 KiB of JSON) is refused before anything is read
  or sent: GitHub's limit counts characters, and a refused result after
  a send made an agent send the write twice.

## Note 2026-10-24: `sync`, `next`'s limit, the writes cap (NEX-230)
- `sync` runs `ngt sync`: an MCP-only client has no shell, and
  `search` and `pr_overlap` read only the cache. It writes the local
  cache, never GitHub, so it keeps `readOnlyHint: true`. It takes no
  argument (`--full` stays in the shell: it makes every cursor answer
  `cursor_gone`).
- `next` takes `limit` (30 by default, at most 50): a row is about
  1 KB (1.5 to 2 KB with many areas), so a queue of about 60 PRs went
  over the 64 KB result limit.
- With them, and shorter argument and description texts (the `sync`,
  `pr` and `fields` arguments, `pr_overlap`, `search`, `sync`), the
  default `tools/list` holds 13,110 bytes, under the 13 KB cap. The
  `--allow-writes` form holds 14,827 bytes: its cap is now 15 KB, as
  the note of 2026-10-23 foresaw. A tool's `title` is display text and
  may change, as its description may; the gate keeps its hints.

## Note 2026-10-24: `xray_pr` pages (NEX-228)
- A commit record takes 370 to 460 bytes, so a PR with more than about
  150 commits (GitHub lists up to 250) was over the 64 KiB result limit
  for every call. `xray_pr` now takes `limit` (default 100, at most
  120) and `after` (the `end.next` of the call before), as `activity`
  does. The refusal of a result over the limit names only the
  arguments of the tool that was called.
- After NEX-230, the two arguments (with `after` in activity's words
  and a shorter description) take the default `tools/list` to 13,274
  bytes, under its 13 KB cap, and the `--allow-writes` form to 14,991
  bytes, under its 15 KB cap.

## Note 2026-10-25: `agent_context`, the caps (NEX-236)
- Founder decision (2026-10-25, "CLI now, one MCP tool"): `pr show`,
  `pr list` and `agent-context` ship in the CLI; MCP gets one tool,
  `agent_context`, which runs `ngt agent-context --json` and returns its
  records (not Markdown: a tool returns `{meta, items, end}`). One call
  replaces the four or five an agent made before it worked on a PR.
  No `pr_show` or `pr_list` tools.
- Its smallest useful form takes 1,298 bytes: `pr`, `trusted_only`
  (the safety filter for thread comments) and `sync`, a one-sentence
  description, and an output schema with ten row types. `max_bytes` is
  left out: the CLI's 32 KB budget stays under `RESULT_MAX_BYTES`
  (64 KiB). The default `tools/list` grows from 13,284 to 14,582 bytes,
  so its cap is now 14.5 KB (14,848 bytes): 14 KB would have meant
  cutting the shared argument texts of the other tools. The
  `--allow-writes` form grows from 15,001 to 16,299 bytes; its cap is
  now 16 KB (16,384).

## Note 2026-11-14: `pr_show`, `xray_path`, `ci`, `ci_checks`, the caps (NEX-404)

- Founder decision (2026-11-14): `pr_show` and `xray_path` join MCP,
  trimmed to the arguments agents need, and the caps rise only as far
  as measured. This replaces the "no `pr_show`" of 2026-10-25: an
  MCP-only client had no way to read a PR's description and reviews,
  or a file's history before an edit. `pr_list` stays out: `next` and
  `agent_context` cover the user's PRs.
- `pr_show` takes `pr` and `sync` (1,103 bytes): no `max_bytes`, as
  `agent_context`, since the CLI's 32 KB budget keeps a result under
  `RESULT_MAX_BYTES`. `xray_path` takes `repo`, `path` and `sync`
  (1,132 bytes): no `since`, so the CLI's 30 days. The default
  `tools/list` grows from 16,171 to 18,408 bytes, so its cap is now
  18 KB (18,432); the `--allow-writes` form from 17,888 to 20,125
  bytes, its cap now 20 KB (20,480).
- After NEX-403 merged, `ci` (the board: `sync` only, 996 bytes) and
  `ci_checks` (a PR's checks: `pr` and `sync`, 1,064 bytes) joined too
  (founder, 2026-11-14). `ci_checks` runs `ngt ci <PR> --needs-look`
  (founder, 2026-11-15): only the checks that need a look, with
  `meta.counts` for all. On pytorch, 24 of 30 recent PRs have 159 to
  412 checks, and #194970's 159 check records were 65,624 bytes, over
  `RESULT_MAX_BYTES`: the tool was refused and an MCP-only agent got
  nothing. The board lists at most 10 checks per PR, with
  `checks_left_out`. The default `tools/list` holds 20,470 bytes,
  under a 20 KB cap (20,480); the `--allow-writes` form holds 22,187
  bytes, under a 22 KB cap (22,528).
- NEX-416 (2026-11-15) kept both tools under `RESULT_MAX_BYTES`
  without a new argument, so `tools/list` did not grow: `ci_checks`
  lists at most 20 running checks and 48 KiB of check rows
  (`meta.left_out`; 400 running checks were 171,754 bytes, 300
  cancelled ones about 131 KB), and the board's JSON rows stay under 48
  KiB: 5 checks per PR, then the last PRs, counted in
  `meta.mine_left_out` (20 red PRs were 82 KB).
- NEX-419 (2026-11-17): branch and queue rows were never cut, so a
  board whose branches alone passed the budget lost every PR and stayed
  over it. Now every row has a place in one order of claim (my failing
  PRs, red branches, my other PRs, the queue, branches green after a
  re-run), the rows never pass 52 KiB, and `meta.branches_left_out`
  and `meta.queue_left_out` count the rest. A test board of 113,571
  bytes of rows (3 failing and 2 running PRs, 10 branches, 60 queue
  rows) gives 53,737 bytes of MCP JSON. `tools/list` did not change.

## Work limits (2026-11-04)

The server limits active CLI calls to eight and rejects excess calls before
execution. Eight permits small parallel read batches; it is a conservative
work bound, not a measured throughput optimum. There is no application
wait queue. Reads observe the SDK's cancellation token. Admitted sends
finish and retain their slot; cancellation is not evidence that a host
write did not apply. The CLI spec defines the error and retry contract.

The transport tests use the existing approved `tokio` workspace dependency
as a dev dependency of `ngt-mcp`. No package, version or runtime dependency
is added. Production admission uses a standard-library atomic counter;
read cancellation uses the SDK token's `run_until_cancelled` method.

## Note 2026-12-30 (#1024): revision 2026-07-28

- `ngt mcp` serves both kinds of client: `server/discover` and calls with
  their version in `_meta`, and the old `initialize`. The tests drive both
  with raw JSON-RPC (`a_new_client_discovers_the_server_and_can_fall_back`,
  `an_old_client_gets_its_own_revision`).
- The refusal of a ninth call has the code -31000. The revision keeps
  -32000 to -32019 for itself.
- `readOnlyHint` stays `true` on `sync`: it changes only ngt's own cache.
  With `false`, clients ask before each sync.
- The lock file no longer holds `chrono` for rmcp, but `jiff`.
- An unknown tool gets the JSON-RPC error `-32602`, in every revision: it
  was an `isError` result before. A bad argument stays a result, because an
  agent can correct it. The refusal takes no tool slot.
- rmcp writes `serverInfo` only into `server/discover`. gic adds it to the
  `_meta` of each tool result and of `tools/list`, for clients of this
  revision only.

## Note: `gic mcp --trusted-only`

- The maintainer decided on 2026-12-30 to add the option. The user
  sets it when the server starts; no tool argument changes it, so
  `tools/list` does not grow.
- One filter over the result, not a flag on each command: it covers a new
  tool by itself, and it fails closed.
- Titles go too. A list then shows number, author and state, which is
  enough to ask the user. A title can hold an order as well as a body.
- The rows now carry GitHub's `authorAssociation` (`author_association`).
  It costs no rate limit: one field more on nodes that gic reads anyway.
- Rejected: a stored list of a repo's members. It needs more reads and a
  token that may read them, and it is keyed on logins, which change hands.
- Rejected: to trust a commit that GitHub links to no PR, because only a
  person with write access can push it. In `cli/cli` two such commits came
  in by a PR merge, and a stranger's PR can reach the branch through
  another one. Its message is left out.
- GitHub shows a private membership only to members of the organization.
  To other readers that person is a `CONTRIBUTOR`, and their text goes
  too: in `cli/cli`, 21 of 64 reviews by people with write access
  (2026-12-31).
- Issue fields: GitHub does not say who set a value, and whoever opens an
  issue can send some. So a `text` field counts as the text of the issue's
  author. A field value that GitHub suggests goes with it. Options,
  numbers and dates stay.
- Not yet read, so always left out: the tie of PRs in `xray_path`'s merged
  list and of duplicate PRs in `next`. Their titles stay only when the
  account itself wrote them.
