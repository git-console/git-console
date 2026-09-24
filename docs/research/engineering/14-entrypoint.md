# Entrypoint: startup, output, failures, crashes, logs, tests

Date: 2026-09-24. For NEX-20. [E] evidence, [I] inference.

## 1. Entrypoint structure

- Codex: `main` dispatches on the subcommand; none runs the TUI, `exec` runs headless. The TUI refuses to start when stdin or stdout is not a terminal. The TUI crate denies `print_stdout` and `print_stderr`. [E] https://raw.githubusercontent.com/openai/codex/main/codex-rs/cli/src/main.rs , https://raw.githubusercontent.com/openai/codex/main/codex-rs/tui/src/lib.rs
- gh: exit codes 0 ok, 1 error, 2 cancel, 4 auth, 8 pending; a closed pager pipe exits 0. With `--json`, errors still go to stderr as plain text; piped output without `--json` is TSV. [E] https://raw.githubusercontent.com/cli/cli/trunk/internal/ghcmd/cmd.go
- gh detects agents from env vars (`CLAUDECODE`, `CODEX_SANDBOX`, `AI_AGENT`, …) and prints full help on usage errors for them. [E] https://raw.githubusercontent.com/cli/cli/trunk/internal/agents/detect.go
- jj: `main() -> ExitCode`; `Error:` plus `Hint:` lines; strips control characters from content on a terminal. [E] https://raw.githubusercontent.com/jj-vcs/jj/main/cli/src/command_error.rs
- rootle: panic hook first; idempotent terminal restore with an `ACTIVE` flag; SIGTERM and SIGINT handled. [E] https://raw.githubusercontent.com/rootledev/rootle/main/crates/rootle/src/terminal.rs
- k9s without a terminal prints an `/dev/tty` error plus full usage, and `k9s info` prints ANSI colour when piped. Anti-pattern. [E]
- Agent shells: in Claude Code all three standard streams are non-terminals while `TERM=xterm-256color`. Never use `TERM` to detect a terminal. Codex `exec_command` defaults to no PTY. [E] `std::io::IsTerminal` is enough.

## 2. Agent-friendly output

- Arcjet: error `{"error","code","remediation"}`; JSON is the default when stdout is not a terminal; no fuzzy "did you mean" for agents. [E] https://blog.arcjet.com/designing-a-cli-for-ai-agents/
- Hugging Face `hf`: agent mode from env detection; data on stdout, hints and errors on stderr; 94 % vs 84 % task success. [E] https://huggingface.co/blog/hf-cli-for-agents
- Vercel: `{status, reason, message, hint, next}`; CVE-2026-44479 echoed a `--token` value into suggested commands. Never put secrets or host text into a remediation. [E] https://github.com/vercel/vercel/security/advisories/GHSA-pgf8-2hgj-grqg
- AWS CLI: `--cli-error-format json` on stderr. [E]

## 3. Config UX

- lazygit: `--print-config-dir`, `--config` prints defaults, published schema. A "cannot find config" discussion was really a mistyped key, which supports unknown-key warnings. [E] https://github.com/jesseduffield/lazygit/discussions/2464
- k9s `info` and `hx --health` print paths. gh-dash writes a default config on first run, which freezes old defaults; we do not. [E/I]

## 4. First-run and failures

- gh adapts the auth hint to context (Actions, other CI, local) and suggests `gh auth refresh` on 401. [E] https://raw.githubusercontent.com/cli/cli/trunk/pkg/cmd/root/help.go
- `gh auth token` takes about 50 ms, `gh auth status` about 350 ms (network). Token lookup belongs in a worker, never before the first paint. [E/I]
- Responses carry `X-OAuth-Scopes` and `X-Accepted-OAuth-Scopes`; check scopes when a 403 or 404 arrives, not up front. [E]

## 5. Panic and signals

- `ratatui::init` installs a hook that only leaves raw mode and the alternate screen; it does not pop keyboard flags. We use our own init and restore. [E] https://raw.githubusercontent.com/ratatui/ratatui/main/ratatui/src/init.rs
- Codex hook: restore, log, previous hook; a PTY-backed panic test. yazi handles INT, QUIT, HUP, TERM, TSTP and CONT. Codex suspends with `kill(0, SIGTSTP)` in `unsafe`. [E]
- In raw mode Ctrl-C and Ctrl-Z arrive as keys. Without SIGTERM and SIGHUP handling, `kill` leaves the terminal broken. [E/I]

## 6. Log writer

- tracing's fmt layer does one `write_all` per event. A `File` writer on the render thread would put disk I/O on the render path. [E] https://github.com/tokio-rs/tracing/blob/v0.1.x/tracing-subscriber/src/fmt/fmt_layer.rs
- tracing-appender and Codex use a bounded queue and a writer thread that drops and counts when full. Codex removed an unbounded log. [E]

## 7. Tests

- Codex, jj and uv use assert_cmd plus insta. `portable-pty` depends on anyhow, which we ban. `CARGO_BIN_EXE_ngt` with `std::process::Command` and insta JSON snapshots needs no new dependency. [E/I]

## Conclusions (applied in NEX-20)

- One `ngt` bin crate; `tui`, `cli`, `mcp` are libraries. The TUI crate denies printing.
- Mode: a command runs headless; no command plus stdin and stdout terminals opens the TUI; otherwise a usage error, exit 2.
- Output mode is decided before parsing: `--json` anywhere or stdout not a terminal gives JSON, so usage errors are JSON too.
- Error JSON on stderr: `{"error":{"code","message","remediation"}}`; `remediation` omitted when unknown. Human form: `error:` plus `hint:`.
- Panic hook: restore the terminal, log with backtrace, flush the log (500 ms cap), print one line with the log directory; exit status 101.
- Log writer: bounded queue (4096), writer thread, drop and count when full, UTC day files `ngt.YYYY-MM-DD.log` at 0600 in a 0700 directory, newest 7 kept.
- Tests run the real binary with a clean environment and temporary directories.
- Deferred with owners: SIGTERM, SIGHUP and SIGINT handling in the TUI (NEX-13); Ctrl-Z suspend (new issue); broken-pipe exit 0 for list output and control-character stripping of host text (NEX-11); scope hint on 403 (NEX-14).
