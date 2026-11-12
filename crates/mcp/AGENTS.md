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
  validated static tool names in ngt. Test the real binary at INFO and DEBUG.
- `ngt mcp` (NEX-174, ADR 0028): a tool builds the CLI command line
  (`--flag=value`, values after `--`) and runs `ngt_cli::run`; never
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
  `crates/ngt/tests/cli.rs`); the stateless revision needs
  `io.modelcontextprotocol/protocolVersion` and `…/clientCapabilities`
  in each request's `_meta`.
- `xray_compare` (NEX-345) raised the `tools/list` caps to 16 KB and 18
  KB (16,079 and 17,796 bytes): a tool with paging costs about 1.5 KB,
  most of it the output schema. Measure both forms before a new tool.
