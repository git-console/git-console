# Notes for agents: crates/mcp

The rules are in the root `AGENTS.md`; read it first. These notes hold
for work in `crates/mcp`. Add a note here when you learn something about
this part that the next agent needs. Keep it short, factual and
actionable.

## Learned so far
- Keep admission outside the CLI runner, with no wait queue. A cancelled
  read releases its slot; an admitted send keeps it until completion.
  rmcp drops responses for cancelled requests, even when writes finish.
  Test SDK dispatch over JSON-RPC, not only the `call` helper.
- MCP dependency logs can contain client text even at INFO/WARN (cancellation
  reasons, metadata and request IDs). Keep `rmcp` logs disabled; log only
  validated static tool names in gic. Test the real binary at INFO and DEBUG.
- `gic mcp` (NEX-174, ADR 0028): a tool builds the CLI command line
  (`--flag=value`, values after `--`) and runs `gic_cli::run`; never
  write a second implementation in `crates/mcp`. A new tool or argument
  updates the golden `tools/list` snapshot; its gate refuses removals
  and new required arguments, and `tools/list` stays under 16 KB (ADR
  0028; NEX-207 raised it from 12 KB, NEX-236 from 13 KB, each with a
  measured reason).
  rmcp logs whole results at `debug` and client text at `info`: the
  binary turns every `rmcp` target off, and rmcp's own error text (it
  quotes the client's first message) never reaches the log (NEX-210).
  A send's result is never refused for its size: after a send, "too
  large" reads as "nothing happened" and an agent sends again. A `body`
  over `BODY_MAX_BYTES` is refused before anything runs. Test with raw JSON-RPC lines (`mod mcp` in
  `crates/gic/tests/cli.rs`); the stateless revision needs
  `io.modelcontextprotocol/protocolVersion` and `…/clientCapabilities`
  in each request's `_meta`.
- `xray_compare` (NEX-345) raised the `tools/list` caps to 16 KB and 18
  KB (16,079 and 17,796 bytes): a tool with paging costs about 1.5 KB,
  most of it the output schema. Measure both forms before a new tool.
- `pr_show`, `xray_path`, `ci` and `ci_checks` (NEX-404) raised the
  caps to 20 KB and 22 KB (20,470 and 22,187 bytes): a trimmed tool
  costs about 1 to 1.1 KB, half of it the output schema. `ci_checks`
  runs `ci --needs-look <PR>` (founder, 2026-11-15: a pytorch PR's 159
  check records were 65,624 bytes, over `RESULT_MAX_BYTES`), whose
  records `gic schema` names `ci checks`. A tool whose command needs a
  fixed flag puts it in `command` with the words. The "too large" hint names only optional
  arguments: a required one (`xray_path`'s `repo`) asks for nothing
  less.
- A tool with no paging argument keeps its result small in core
  (NEX-416): `ci_checks` lists at most 20 running checks and stops at
  `agent::NEEDS_LOOK_MAX_BYTES`; `ci` cuts its rows at
  `agent::BOARD_MAX_BYTES`. Each cut is counted in a `*left_out`
  field. A cut that keeps only one kind of row fails when the other
  kinds alone fill the budget (NEX-419: branch and queue rows were
  never cut): give every kind of row a place in one order of claim.
  Cap a count only with a byte budget behind it: the review of #594
  found 300 cancelled checks uncapped. Size tests use pytorch-like
  check names (`checks_detail` in `agent.rs`) and the MCP JSON shape (`json_bytes`).
- The issue tools (NEX-425) raised the caps to 24 KB and 26 KB
  (24,314 and 26,467 bytes): three read tools of 1.1 to 1.2 KB, and
  the issue kinds and their arguments in both write tools (about 540
  bytes each). An argument's text names no kinds: `KIND_PARAMS`
  refuses a wrong one. `issue_transfer` is not a kind (founder, review
  of #603): the CLI keeps it. Writes of a new object go into `pr_write_plan` and
  `pr_write_send` as kinds, with their own target argument (`issue`),
  never as new tools; `KIND_PARAMS` refuses an argument a kind does
  not take, and a tool's `pr` is optional there.
- `triage_queue` (NEX-424) raised the caps to 26 KB and 28 KB (25,507
  and 27,660 bytes): one read tool of 1,193 bytes, trimmed as `issues`
  is to `repo`, `limit` and `sync`. It runs `issue triage`, whose
  records `gic schema` names `issue triage`. The review of #610 cut its
  description by 25 bytes (25,480 and 27,631 by the snapshots' compact
  JSON); the title is in `title` and `annotations.title` for every
  tool, so a cut there is one for all tools.
- `filter` of `activity` and `landed` (NEX-414) took 200 bytes each:
  25,879 and 28,032 bytes of the 26,624 and 28,672 the caps allow. The
  next tool or argument needs a measured raise or a cut.
- `path`, `line` and `side` of the write tools (comments on lines of the
  diff) raised the caps to 27,136 and 29,696 bytes: 26,776 and 29,217
  with them.
- `--trusted-only` is one filter over the printed JSON
  (`gic_core::trusted::leave_out`), so no tool can forget it. It fails
  closed: a row with no tie, or with a word GitHub adds later, loses its
  text. A new string field in a record fails
  `every_string_of_every_tool_is_text_or_a_name` until you choose: free
  text goes into `TEXT`, a name into the test's `NAMES`. A new record
  with free text carries its author's tie (`author_association`, or
  `pr_author_association` for a PR's), or the option hides all of it.
  Never decide from a stored list of logins (a login can go to another
  person), from git's author of a commit (anyone can write one) or from
  `pr: "direct"` (GitHub links no PR to some commits of a merged PR).
- An agent copies argument values from a tool's text. Test a text with a
  real agent: `fields` of `landed` first named no time field, and three
  of three runs took `at` from the text of `activity` and got an error.
  With `landed_at_ms` named, five of five asked right in one call, with
  27,000 input tokens where the old text took 40,000. Claude Code puts a
  result of about 50 KB into a file, which an agent without a shell
  cannot read. The caps of `tools/list` are almost full: the next tool or
  argument needs a measured raise or a cut.
