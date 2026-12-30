# 0011. One binary, one clap grammar, and app foundations

Date: 2026-09-24
Status: Accepted 2026-09-24. One binary by the founder (NEX-16); dependencies
after vetting (`docs/research/engineering/13-dependency-vetting.md`).
Amended 2026-10-26: versions name the major only, see the note at the end.
Amended 2026-11-08 (#419): the test server is httpmock, not wiremock (ADR 0032).
Amended 2026-12-30 (#1036): rusqlite 0.44, which bundles SQLite 3.55.0; see the
note at the end.

## Context
The skeleton has two binaries (`ngt`, `ngt-cli`). The brief wants one command
grammar for the TUI `:` bar, the CLI and MCP. M1 needs config, errors, logs,
panics and a runtime shape before the first view.

## Decision
- **One binary.** No subcommand with stdin and stdout on a TTY opens the TUI.
  No subcommand otherwise prints usage to stderr and exits 2. It never waits
  for input. The `tui` and `cli` crates stay libraries; a thin bin crate picks one.
- **Grammar.** `core::grammar::Command` is a clap-derive enum. The CLI wraps it
  with output flags (`--json`, `--fields`, …). The `:` bar parses with
  `multicall`, `shlex::split` and `try_parse_from`, after expanding aliases.
  Help goes to a pane, errors to the status line. Bar completion walks the clap
  `Command`. MCP tools reuse the same leaf structs through schemars (later).
  A golden table maps bar string, CLI argv and MCP JSON to the same `Command`.
- **Config.** `serde` + `toml`, every field defaulted; no file means defaults.
  Unknown keys warn (`serde_ignored`), never fail. A JSON Schema is generated
  and checked by a test.
- **Errors.** `thiserror` in library crates. `core::Error` gives a `code`, a
  message and a remediation. `main` returns `ExitCode` from a
  `Result<_, core::Error>`; no `anyhow`. Exit codes:
  0 ok, 1 other error, 2 usage, 3 auth, 4 not found, 5 rate limited,
  6 refused write, 130 interrupted. A closed pipe exits 0 quietly.
- **Logs and panics.** `tracing` with `tracing-subscriber` (`fmt`, `registry`,
  `filter::Targets` for `NGT_LOG`, no `env-filter`). Our own daily file writer
  in the state directory keeps the newest 7 files (about 70 lines; replaces
  `tracing-appender`, which printed to stderr on first use and has pruning bugs). Nothing is written to the
  terminal while the TUI runs. Our own panic hook: restore the terminal, log
  the panic, print one line with the log path.
- **Migrations.** `PRAGMA user_version` plus an ordered list of SQL steps run in
  one transaction (about 30 lines). Replaces `rusqlite_migration`, which pins
  one rusqlite minor per release and is used by none of 12 comparable projects.
- **Runtime.** Built by hand: multi-thread (2 workers) for the TUI,
  current-thread for one-shot CLI commands. One dedicated thread owns the
  SQLite connection (replaces `spawn_blocking` in the brief).

New dependencies, with minimal features pinned in `[workspace.dependencies]`:
clap, shlex, toml, serde_ignored, thiserror, tracing, tracing-subscriber.
Dev only: insta (`json`), wiremock. Deferred: schemars (config schema, MCP).
Not used, and banned in `deny.toml`: anyhow, tracing-appender,
rusqlite_migration, color-eyre, human-panic. Advisory floors: anyhow (unused),
tracing-subscriber ≥ 0.3.20, rustls ≥ 0.23.45.

Approved entries for `[workspace.dependencies]` (copy exactly when first used;
since 2026-10-26 the version names the major only, see the note at the end):

```toml
# UI (ADR 0001)
ratatui = "0.30.2"
crossterm = { version = "0.29.0", features = ["event-stream"] }
tokio = { version = "1.53", features = ["rt", "rt-multi-thread", "macros", "sync", "time", "signal"] }

# Storage (ADR 0002, 0010)
rusqlite = { version = "0.44", features = ["bundled"] }  # 0.44.0 vetted 2026-12-30 (#1036); bundles SQLite 3.55.0

# GitHub client (ADR 0008)
reqwest = { version = "0.13.5", default-features = false, features = ["rustls-no-provider", "http2", "gzip", "json", "system-proxy"] }
rustls = { version = "0.23.45", default-features = false, features = ["aws_lc_rs", "prefer-post-quantum", "std", "tls12"] }  # >= 0.23.45: RUSTSEC-2026-0285. Provider: aws-lc-rs since 2026-10-26, was ring (ADR 0008)
secrecy = "0.10.3"
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"

# Foundations (ADR 0011)
clap = { version = "4.6.7", default-features = false, features = ["std", "derive", "help", "usage", "error-context", "suggestions"] }
shlex = "2.0.1"
toml = { version = "1.1.6", default-features = false, features = ["std", "serde", "parse"] }
serde_ignored = "0.1.14"
thiserror = "2.0.21"
tracing = { version = "0.1.44", default-features = false, features = ["std"] }
tracing-subscriber = { version = "0.3.23", default-features = false, features = ["std", "fmt", "registry"] }  # >= 0.3.20: RUSTSEC-2025-0055

# Tests only
insta = { version = "1.48.0", features = ["json"] }
wiremock = "0.6.5"
```

Dependency policy: minimal features; each new crate's ADR includes its
`cargo tree -d` delta; lockfile diffs are reviewed for new build scripts;
advisories are checked daily; cargo-shear finds unused dependencies;
cargo-vet waits until 1.0.

## Why
- Codex, Claude Code, atuin, television and zellij all ship one binary for TUI
  and headless use. Linking the TUI costs about 0.25 ms at start (measured).
  One name is simpler for agents, docs and packaging.
- clap already defines the CLI; parsing a bar command costs 22 µs (measured).
  helix and nushell wrote their own parsers only because they had no CLI grammar.
- figment is stale since 2024 and `config` is heavy; plain serde is enough.
- jj and gh reserve a generic failure code; we lacked one.
- Codex removed an unbounded TUI log; rolling files with a cap avoid that.
- One DB thread serializes writes and removes `SQLITE_BUSY` handling.

Details: `docs/research/engineering/11-binary-grammar-config-errors-logging.md`,
`docs/research/engineering/13-dependency-vetting.md`.

## Consequences
- `crates/core` depends on clap.
- The brief's exit code list and DB access line change when accepted.
- Measured: 193 crates (213 with dev), clean release build about 40 s,
  dominated by the bundled SQLite build script.

## Amended 2026-10-26: versions name the major only
A version in `[workspace.dependencies]` names the major version only, or the
minor for a 0.x crate: `tokio = "1"`, `rusqlite = "0.40"`. Cargo reads
`"0.40.2"` as `>=0.40.2, <0.41`. A patch number was never a pin, only a
floor that nothing checked. Dependabot moves versions inside that range in
`Cargo.lock` only, so the floors went stale: jiff said 0.2.37 and shipped
0.2.38. `Cargo.lock` holds the exact versions. CI builds with `--locked`, and
dist builds from the lockfile.

A patch floor stays only with a comment that says why: an advisory (rustls
≥ 0.23.46, tracing-subscriber ≥ 0.3.20) or an API that a point release added.
The versions in the approved lists of the ADRs are the versions that were
vetted. Copy their features; write the version in the form above.

## Amended 2026-11-27 (#811): rusqlite 0.43
The approved list said rusqlite 0.40.2 (SQLite 3.53.2). Dependabot moved the
workspace to 0.41 (#405) and 0.42 (#628) and did not change this ADR. The
list now names 0.43, the version vetted in #811. rusqlite 0.43.0 keeps
libsqlite3-sys 0.40.0, so the bundled SQLite is 3.54.1, as with 0.42. The
features do not change (`bundled`). Its one change that ngt can see:
`prepare`, `prepare_cached`, `execute` and `query_row` refuse SQL that is
empty or only a comment (`Error::Empty`); 0.42 prepared it as a statement
that does nothing. ngt never sends such SQL, and `execute_batch` still
skips it. When a bump changes the bundled SQLite, check the SQLite release
log for planner, JSON, FTS5 and WAL changes, and run the plan tests and
`an_old_busy_cache_reads_fast` before and after.

## Amended 2026-12-30 (#1036): rusqlite 0.44
rusqlite 0.44.0 moves the bundled SQLite from 3.54.1 to 3.55.0. The
features do not change. The release logs name no wrong result and no
corruption in 3.54.1 or 3.55.0. What `gic` could see:
- FTS5 refuses `secure-delete` on a contentless-delete table. Schema step 22
  sets it on `pr_fts`, which has external content, so old caches still
  move up.
- The planner reads a partial index as a covering index and has faster
  `LIKE` and materialized CTEs. The plan tests guard our queries.
- A read with STAT4 samples can be prepared again on its first run too,
  not only on later ones. Seven kinds of read, by key, range and JSON
  list, took the same time in both versions (40 rounds each).
- rusqlite's `ffi::Error::extended_code` is a `NonZero<i32>`: only a test
  builds one.

## Amended 2026-12-30: a new crate version waits 7 days
`.cargo/config.toml` sets `registry.global-min-publish-age = "7 days"`
(stable since cargo 1.100). Cargo then picks no version that is younger,
unless `Cargo.lock` names it already. This covers `cargo update`,
`cargo add` and every tool that runs cargo here.

Why: most hijacked releases are found within hours. The bad versions of
`arrayref`, `internment` and `append-only-vec` of 2026-08-20 were on
crates.io for less than two hours. Dependabot's own cooldown holds only
the crates it names: the lock of #1015 had rmcp 3.17.0, two days old,
while its text said 3.15.0.

A security fix that cannot wait gets an exception on one command:
`CARGO_REGISTRY_GLOBAL_MIN_PUBLISH_AGE=0 cargo update -p <crate> --precise <version>`.
