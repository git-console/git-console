# Dependency vetting for ADR 0011

Date: 2026-09-24. Data from crates.io, GitHub and RustSec. "Measured" means
built with rustc 1.98.1 on the founder's Mac with the repo's release profile.

## 1. Supply-chain health

| Crate | Latest (date) | Releases, 12 mo | Owners | MSRV | Advisories | blessed.rs |
|---|---|---|---|---|---|---|
| clap | 4.6.7 (2026-09-14) | 21 | teams rust-cli, clap-rs | 1.85 | none | yes |
| shlex | 2.0.1 (2026-05-17) | 2 | two individuals | 1.46 | RUSTSEC-2024-0006 (`quote`/`join` only, removed in 2.0) | no |
| toml | 1.1.6 (2026-09-10) | 20 | team toml-rs | 1.85 | none | yes |
| serde_ignored | 0.1.14 (2025-09-14) | 0 | dtolnay | 1.61 | none | no |
| thiserror | 2.0.21 (2026-09-23) | 5 | dtolnay | 1.77 | none | yes |
| anyhow | 1.0.104 (2026-07-18) | 4 | dtolnay | 1.68 | **RUSTSEC-2026-0190** (fixed 1.0.103) | yes |
| tracing | 0.1.44 (2025-12-18) | 2 | team tokio-rs | 1.65 | old only | yes |
| tracing-subscriber | 0.3.23 (2026-03-13) | 2 | team tokio-rs | 1.65 | **RUSTSEC-2025-0055** (fixed 0.3.20) | no |
| tracing-appender | 0.2.5 (2026-04-17) | 2 | team tokio-rs | 1.63 | none | no |
| rusqlite_migration | 2.6.0 (2026-05-28) | 4 | one individual | **1.95** | none | no |
| schemars | 1.2.2 (2026-07-27) | 5 | one individual | 1.74 | none | no |
| insta (dev) | 1.48.0 (2026-06-11) | 14 | two individuals | 1.66 | none | yes |
| wiremock (dev) | 0.6.5 (2025-08-24) | **0** | one individual | – | none | no |
| crossterm | 0.29.0 (2025-04-05) | **0** | one individual (repo active) | 1.63 | none | yes |
| ring | 0.17.14 (2025-03-11) | **0** | one individual (rustls team has access) | 1.66 | old only | yes |
| rustls | 0.23.45 (2026-09-14) | 15 | team rustls | 1.71 | **RUSTSEC-2026-0285** (fixed 0.23.45) | yes |

Sources: `https://crates.io/api/v1/crates/<name>`, `https://github.com/rustsec/advisory-db/tree/main/crates/<name>`, https://blessed.rs/crates

Version floors from advisories: anyhow ≥ 1.0.103, tracing-subscriber ≥ 0.3.20, rustls ≥ 0.23.45.

## 2. Alternatives

- **clap**: the only parser with multicall, `try_parse_from`, `render_help()` and doc-comment help. lexopt and pico-args have no derive or help; argh has no multicall. uv, ruff and zellij use `default-features = false`. https://github.com/rosetta-rs/argparse-rosetta-rs
- **shlex**: 2.0 removed the unsafe `quote`/`join`; `split` was never affected. `cc` (builds bundled SQLite) already depends on it. The bar needs quoting for queries such as `--search "is:open label:bug"`.
- **toml**: shares its parser with toml_edit, which can be added cheaply when config writes land. basic-toml is archived. `deny_unknown_fields` fails on the first unknown key and cannot warn, so serde_ignored stays (Codex does the same).
- **Errors**: codex, uv and ruff use anyhow + thiserror; jj and atuin thiserror + eyre. With every failure mapped to `core::Error` and an exit code, anyhow only adds a downcast at the edge. Drop it.
- **Logging**: env_logger writes to stderr; simplelog and fern have had no release since 2024. `env-filter` pulls regex-automata and regex-syntax: +16 s compile, +0.47 MB (measured). `filter::Targets` parses the same `target=level` syntax without regex. tracing-appender open bugs: #3612 (prints to stderr on first use), #3496 (`max_log_files` deletes one too many), #3224. Measured: the bench binary printed "Error reading the log directory/files" to stderr on first run. Removing it drops 11 crates and 0.2 MB.
- **Migrations**: rusqlite_migration pins one rusqlite minor per release and lagged new rusqlite versions by 2–30 days; its MSRV jumped from 1.84 to 1.95 in a minor release. refinery supports only rusqlite ≤ 0.39. None of 12 comparable projects uses either. `PRAGMA user_version` with a list of SQL steps in one transaction is about 30 lines.
- **schemars**: nothing in M1 needs it. rmcp brings it when MCP lands.
- **insta**: `json` feature only; `redactions`, `filters` and `glob` pull pest, regex and globset.
- **wiremock**: used by codex, uv, atuin, rootle; stagnant but dev-only. Fallback: mockito 1.7.

## 3. Comparable projects

| Project | clap | shlex | toml | thiserror | anyhow | tracing-subscriber | tracing-appender | insta | HTTP mock | Migrations |
|---|---|---|---|---|---|---|---|---|---|---|
| codex | ✓ | ✓ | ✓ | ✓ | ✓ | env-filter | ✓ | ✓ | wiremock | sqlx |
| jj | ✓ | ✓ | ✓ | ✓ | – | ✓ | – | ✓ | – | – |
| uv | no-default | – | ✓ | ✓ | ✓ | no-default | – | ✓ | wiremock | – |
| ruff | no-default | – | ✓ | ✓ | ✓ | ✓ | – | ✓ | – | – |
| atuin | ✓ | ✓ | ✓ | ✓ | – | ✓ | ✓ | – | wiremock | sqlx |
| yazi | ✓ | – | ✓ | ✓ | ✓ | ✓ | ✓ | – | – | – |
| zellij | no-default | – | – | ✓ | ✓ | ✓ | – | ✓ | – | none |
| rootle | ✓ | – | ✓ | ✓ | – | own | – | – | wiremock | – |

Evidence: each project's Cargo.toml on GitHub (codex-rs, jj cli, uv, ruff, atuin, yazi, zellij-utils, rootle crates/rootle).

## 4. Policies

- codex, uv and ruff run cargo-deny; codex and ruff also run cargo-shear (unused dependencies). uv and ruff set `default-features = false` almost everywhere. https://raw.githubusercontent.com/openai/codex/HEAD/codex-rs/deny.toml
- cargo-vet: none of codex, uv, ruff, jj or atuin uses it; public audit sets do not cover our crates; about 200 exemptions to start. Revisit at 1.0.
- Incidents: typosquats `faster_log`, `async_println` (2025-09); crates.io phishing (2025-09); typosquats on tracing and log names (2026); the arrayref owner-account compromise with a malicious build script, live 86 minutes (2026-08-20). https://blog.rust-lang.org/2026/08/20/supply-chain-attack-on-arrayref/
- Lessons: lockfile committed and `--locked`; review lockfile diffs, especially new build scripts; copy crate names exactly; prefer crates with an org or several owners; check advisories daily.

## 5. Measurements (measured)

| Variant | Crates | Clean release | Binary |
|---|---|---|---|
| serde, serde_json, rusqlite only | 23 | 16.9 s | 2.10 MB |
| proposed set, minimal features | 65 | 20.8 s | 3.02 MB |
| proposed set, default features + env-filter | 89 | 27.5 s | 3.68 MB |
| minimal without tracing-appender | 54 | 20.7 s | 2.82 MB |

- The bundled SQLite build script (13.7 s) is the critical path.
- Full stack with ratatui, tokio, reqwest, rustls: 193 crates, 213 with dev dependencies.
- Duplicate versions in the full stack: base64, core-foundation, hashbrown, syn.

## Conclusions

See ADR 0011: approve clap, shlex, toml, serde_ignored, thiserror, tracing,
tracing-subscriber with minimal features; insta and wiremock for tests.
Replace anyhow, tracing-appender and rusqlite_migration with small own code.
Defer schemars. Add deny bans and daily advisory checks.
