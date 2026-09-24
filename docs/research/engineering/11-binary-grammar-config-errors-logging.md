# Binary shape, grammar, config, errors, logging, runtime

Date: 2026-09-24. For NEX-16, NEX-13, NEX-14. Measurements ran on the
founder's Mac (M3 Pro), rustc 1.98.1, workspace release profile.

## 1. One binary or two

- Tools with both a TUI and a headless mode use one binary: Codex (`codex` opens the TUI, `codex exec` is headless; it exits with "stdin is not a terminal" before starting the TUI), Claude Code (`claude -p`), atuin (`atuin search -i`), television, zellij (`zellij action`).
  https://raw.githubusercontent.com/openai/codex/main/codex-rs/cli/src/main.rs , https://docs.atuin.sh/18.19/reference/search/ , https://zellij.dev/documentation/cli-actions.html
- yazi ships a separate `ya` for plugins and pub/sub with a running instance; no stated reason. https://yazi-rs.github.io/docs/cli/

Measured (`--version`, median of 300–400 spawns, about 2 ms is spawn overhead):

| Binary | Size | Median |
|---|---|---|
| clap + serde_json | 0.66 MB | 2.0–2.3 ms |
| + ratatui + crossterm | 0.94 MB | 2.3–2.6 ms |
| Full M1 stack | 5.44 MB | 3.4–4.1 ms |

Linking the TUI costs about 0.25 ms. A headless `list` that builds a runtime, opens SQLite, builds the HTTP client and parses TOML took 6.3–6.6 ms.

## 2. One grammar for `:` bar, CLI and MCP

- clap 4.6: `multicall(true)` treats the first token as the subcommand; `try_parse_from` never exits; `--help` returns `DisplayHelp` and `render_help()` gives plain text for a TUI pane. https://docs.rs/clap/latest/clap/struct.Command.html
- Measured: `shlex::split` plus `try_parse_from` of a full `pr list …` command, building `Command` each time: 22 µs. A typo gives "a similar subcommand exists: 'list'".
- k9s splits on spaces with its own quoting; aliases may carry arguments and resolve recursively. https://k9scli.io/topics/aliases/
- helix and nushell wrote their own parsers; we already have clap as the CLI grammar.
- `clap_complete`'s dynamic engine is still `unstable-dynamic`. A walker over `get_subcommands()` / `get_arguments()` is about 80 lines. https://docs.rs/clap_complete/latest/clap_complete/engine/index.html
- MCP: `rmcp` 3.4 (official SDK) builds tool schemas with schemars 1.2, which follows serde attributes and doc comments. One leaf struct can derive `clap::Args + Serialize + Deserialize + JsonSchema`. https://docs.rs/rmcp/latest/rmcp/
- Output flags (`--json`, `--fields`) stay out of the shared enum. Keybindings build `Command` values, not strings.

## 3. Config

- macOS `~/.config`: helix, gh-dash, atuin, gh. `~/Library/Application Support`: k9s, lazygit.
- `figment` last released 2024-05 (stale). `config` 0.15 is active but heavy. Plain `serde` + `toml` 1.x with `#[serde(default)]` is enough.
- Unknown keys: warn, never error, so an older binary accepts a newer config. `serde_ignored` collects ignored paths.
- A JSON Schema from `schemars`, checked by a test, gives editor completion through taplo's `#:schema` directive. https://taplo.tamasfe.dev/configuration/directives.html
- Short explicit env list: `NGT_CONFIG_DIR`, `NGT_LOG`, `NO_COLOR`, `GH_TOKEN`, `GITHUB_TOKEN`.

## 4. Errors

- Codex: thiserror + anyhow, color-eyre in the TUI. jj: thiserror, `CommandError { kind, error, hints }`, exit 1 user, 2 CLI, 255 internal. uv: anyhow + thiserror. gh exit codes: 0 ok, 1 fail, 2 cancelled, 4 auth. https://raw.githubusercontent.com/jj-vcs/jj/main/cli/src/command_error.rs , https://cli.github.com/manual/gh_help_exit-codes
- color-eyre last released 2025-05. Our error surface is JSON, not rich diagnostics.

## 5. Logging and panics

- Codex: `tracing-appender` non-blocking file, `EnvFilter`; it removed an unbounded TUI log. Panic hook restores the terminal, logs, then calls the previous hook. yazi logs to the XDG state dir. gitui prints "closed due to an unexpected panic". https://raw.githubusercontent.com/openai/codex/main/codex-rs/tui/src/lib.rs , https://raw.githubusercontent.com/sxyazi/yazi/main/yazi-fm/src/logs.rs
- `tracing-appender` 0.2.5 `rolling::Builder` supports `max_log_files`. https://docs.rs/tracing-appender/latest/tracing_appender/rolling/struct.Builder.html
- `human-panic` pulls sysinfo, uuid and backtrace and writes TOML reports to temp.

## 6. Runtime and database access

- Codex builds the runtime by hand: multi-thread for the TUI, current-thread for light paths. atuin uses current-thread for most commands.
- A dedicated thread owning the `rusqlite::Connection`, fed by a channel of closures, serializes writes (no `SQLITE_BUSY`) in about 60 lines. `tokio-rusqlite` does the same but is not worth a dependency.

## 7. Dependency budget (measured)

- 206 crates normal, 231 with dev dependencies. Clean release build 39.6 s. Duplicate versions: base64, core-foundation, hashbrown, syn.
- All licences fit `deny.toml`. WTFPL and Unicode-DFS-2016 appear only in ratatui's optional termwiz and termina backends; keep them off.
- `rusqlite_migration` 2.6 needs rustc 1.95 (we pin 1.98.1). `shlex` current is 2.x.

| Crate | Version | Licence |
|---|---|---|
| ratatui / crossterm | 0.30.2 / 0.29.0 | MIT |
| tokio | 1.53 | MIT |
| rusqlite (bundled) / rusqlite_migration | 0.40.2 / 2.6.0 | MIT / Apache-2.0 |
| reqwest / rustls / ring | 0.13.5 / 0.23.45 / 0.17.14 | MIT-Apache / Apache-ISC-MIT / Apache-ISC |
| serde / serde_json / toml / serde_ignored | 1.0 / 1.0 / 1.1 / 0.1.14 | MIT-Apache |
| clap / shlex | 4.6 / 2.0 | MIT-Apache |
| secrecy | 0.10.3 | Apache-MIT |
| tracing / tracing-subscriber / tracing-appender | 0.1 / 0.3 / 0.2.5 | MIT |
| thiserror / anyhow | 2.0 / 1.0 | MIT-Apache |
| schemars (config schema, later MCP) | 1.2 | MIT |
| insta / wiremock (dev) | 1.48 / 0.6.5 | Apache / MIT-Apache |

## Conclusions

See ADR 0011 (Proposed).
