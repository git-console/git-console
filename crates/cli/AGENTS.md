# Notes for agents: crates/cli

The rules are in the root `AGENTS.md`; read it first. These notes hold
for work in `crates/cli`. Add a note here when you learn something about
this part that the next agent needs. Keep it short, factual and
actionable.

## Learned so far
- `--after` and `--limit` are global flags (`Cli` in
  `crates/cli/src/lib.rs`): a command that pages (`pr threads`, `xray
  pr`) reads them in `ngt_cli::run` and refuses the ones it does not
  take. An MCP read that can pass 64 KiB needs a paging argument; the
  refusal names only the tool's own arguments (`too_large_remediation`,
  NEX-228). `xray pr` cursors bind to the head, the last oid printed and the
  detail's read time: positions shift under one head after a retarget.
- `serde_json::Value`'s `Display` ignores width and alignment:
  `format!("{:>3}", v["n"])` does not pad. Take the number out first.
- `pr list` and `pr show` run in the shell now (NEX-236). A test that
  needs a command that is not implemented uses `ngt ci <PR>` (the
  checks view, TUI only).
