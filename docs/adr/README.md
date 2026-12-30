# Architecture decision records

One file per decision. Number them in order. Never rewrite a decision after it
is accepted. A changed decision gets a new ADR that supersedes it. A small
change that keeps the decision (a detail an issue settled) is an amendment:
update the status line ("Amended by NEX-n") and add a dated "Amended by"
note; leave the original text. Add an ADR for every new dependency.

Template: `0000-template.md`.

## Index

The status column is the first words of each file's status line; the file
holds the amendments.

| ADR | Decision | Status |
|---|---|---|
| [0001](0001-rust-ratatui-crossterm-tokio.md) | Rust with ratatui, crossterm and tokio | Accepted |
| [0002](0002-rusqlite-wal-fts5.md) | rusqlite with SQLite in WAL mode and FTS5 | Accepted |
| [0003](0003-conditional-polling-not-webhooks.md) | Conditional polling with ETags, not webhooks | Accepted, partly superseded by 0007 and 0013 |
| [0004](0004-timestamps-unix-ms.md) | Timestamps as INTEGER Unix milliseconds | Accepted |
| [0005](0005-glyphs-unicode-default.md) | Unicode glyphs by default, Nerd Font opt-in | Accepted |
| [0006](0006-stable-ids-and-readable-refs.md) | Stable IDs plus readable references | Accepted |
| [0007](0007-adaptive-polling.md) | Adaptive polling per data kind | Accepted |
| [0008](0008-own-github-client.md) | Own GitHub client on reqwest, with aws-lc-rs | Accepted |
| [0009](0009-release-ci-and-workflow.md) | Release tooling, CI baseline and change workflow | Accepted |
| [0010](0010-cache-layout-and-fts.md) | Cache per account, membership model, external-content FTS | Accepted 2026-09-24 |
| [0011](0011-binary-grammar-and-foundations.md) | One binary, one clap grammar, and app foundations | Accepted 2026-09-24 |
| [0012](0012-futures-core.md) | futures-core to read crossterm's event stream | Accepted 2026-09-24 |
| [0013](0013-graphql-search-for-review-queue.md) | GraphQL search for the review queue | Accepted |
| [0014](0014-speed-gates.md) | Speed gates: gungraun, a pseudo-terminal test and vt100 | Accepted 2026-09-25 |
| [0015](0015-shared-sync-schedule.md) | One poll per section, shared through the cache | Accepted 2026-09-25 |
| [0016](0016-ctrl-z-job-control.md) | Ctrl-Z through rustix's `process` feature | Accepted 2026-09-25 |
| [0017](0017-pr-detail.md) | PR detail: one query, stored as a snapshot | Accepted |
| [0018](0018-tui-input.md) | tui-input for one-line inputs, with our own key map | Accepted 2026-09-25 |
| [0019](0019-review-writes.md) | Review writes: prepare, confirm, send once | Accepted 2026-09-25 |
| [0020](0020-jiff-local-time.md) | jiff for local times in views | Accepted 2026-09-26 |
| [0021](0021-similar-word-level-diff.md) | similar for word-level changes in diffs | Accepted 2026-09-27 |
| [0022](0022-syntect-two-face-diff-syntax-colour.md) | syntect and two-face for diff syntax colour | Accepted 2026-09-27 |
| [0023](0023-proptest-model-test.md) | proptest for a model-based test of section sync | Accepted 2026-09-29 |
| [0024](0024-rerun-failed-jobs.md) | Re-run failed jobs: a REST write in the three steps of 0019 | Accepted 2026-09-29 |
| [0025](0025-schemars-record-schema.md) | schemars for the record schema and its drift gate | Accepted 2026-09-30 |
| [0026](0026-host-neutral-section-queries.md) | GitHub's query language moves behind the provider | Proposed |
| [0027](0027-pulldown-cmark-markdown.md) | pulldown-cmark for PR descriptions | Accepted 2026-10-05 |
| [0028](0028-rmcp-mcp-server.md) | rmcp for the MCP server (`ngt mcp`) | Accepted 2026-10-06 |
| [0029](0029-cache-read-connection.md) | A read-only connection beside the cache's writer | Accepted 2026-10-10 |
| [0030](0030-theme-roles-and-terminal-tones.md) | Theme roles and tones from the terminal's background | Accepted 2026-10-31 |
| [0031](0031-toml-edit-config-writes.md) | toml_edit to write the user's config | Accepted 2026-11-01 |
| [0032](0032-httpmock-test-servers.md) | httpmock for the test servers | Accepted 2026-11-08 |
| [0033](0033-demo-media-pipeline.md) | A media pipeline for the demo GIFs and films | Accepted 2026-11-14 |
| [0034](0034-issues-identity-cache-and-sync.md) | Issues: identity, cache and sync | Accepted 2026-11-16 |
| [0035](0035-licence.md) | Licence: MIT OR Apache-2.0 | Accepted 2026-11-24 |
| [0036](0036-follow-standing-and-events.md) | Follow: one standing, a follow file, an event log | Accepted 2026-11-24 |
| [0037](0037-history-file.md) | A history file that outlives the cache | Accepted 2026-11-24 |
| [0038](0038-ngt-demo.md) | `ngt demo`: the app on demo data, with a scripted session | Accepted 2026-11-25 |
| [0039](0039-serde-saphyr-yaml.md) | serde-saphyr to read gh-dash configs | Accepted 2026-11-27 |
| [0040](0040-clap-complete-shell-completions.md) | clap_complete for shell completions | Accepted 2026-12-05 |
| [0041](0041-cargo-nextest.md) | cargo-nextest for the CI tests: keep cargo test | Accepted 2026-12-10 |
| [0042](0042-cargo-about-third-party-notices.md) | cargo-about for the third-party notices | Accepted 2026-11-24 |
| [0043](0043-git-console.md) | The name: Git Console, command `gic`, package `git-console` | Accepted 2026-12-30 |
