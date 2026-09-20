# SQLite schema and stable IDs

Date: 2026-09-20. For NEX-10.

## 1. How comparable projects structure SQLite

**atuin (Rust, sqlx).** Migrations are plain `.sql` files named `YYYYMMDDHHmmss_name.sql` under `crates/atuin-client/migrations/`, applied with `sqlx::migrate!`. The `history` table uses `id text primary key` (a UUID), `timestamp integer` in Unix nanoseconds, and a natural key `unique(timestamp, cwd, command)`. Connection: WAL, `synchronous=Normal`, `optimize_on_close`. Later migrations add `deleted_at` (soft delete) and filtered indexes.
https://github.com/atuinsh/atuin/tree/main/crates/atuin-client/migrations
https://github.com/atuinsh/atuin/blob/main/crates/atuin-client/src/database.rs

**rootle.** Documents a provider seam (NDJSON-RPC over stdio, "four methods make a minimal useful provider") and a 24 h cached update check. No SQLite cache documented. UNVERIFIED whether one exists.
https://github.com/rootledev/rootle

**gitui.** No SQLite. In-memory status cache with a generation counter.

**octobox (Rails).** `notifications` keyed by `github_id bigint` with `unique (user_id, github_id)`. `repositories` unique on `full_name`. Keying by `full_name` breaks on rename or transfer. This is the anti-pattern.
https://raw.githubusercontent.com/octobox/octobox/master/db/schema.rb

**gh-dash.** No local cache.

**Zed (sqlez).** A `migrations(domain, step, migration)` table stores the migration SQL text. On startup it compares the text and fails if a past migration changed. After migrating it runs `PRAGMA foreign_key_check`. 5 s busy timeout because several instances share the DB.
https://raw.githubusercontent.com/zed-industries/zed/main/crates/sqlez/src/migrations.rs

## 2. Host identifiers

**GitHub.** Every object has a numeric database `id`, a `node_id` string, and (issues and PRs) a per-repo `number`. PRs share the issue number space. GitHub says: "persist the global node ID". The 2021 migration replaced legacy base64 IDs with "next" IDs (`PR_kwDO...`). Send `X-Github-Next-Global-ID: 1` to force the new format. Treat IDs as opaque. Legacy IDs still resolve with a deprecation warning; no sunset date.
https://docs.github.com/en/graphql/guides/using-global-node-ids
https://docs.github.com/en/graphql/guides/migrating-graphql-global-node-ids
Third-party analysis: next IDs are `<TypePrefix>_<base64(msgpack [flag, repo_db_id, object_db_id])>`; the database id is in the last 32 bits. https://www.greptile.com/blog/github-ids
Transfers keep issues, PRs and stars; old URLs redirect. https://docs.github.com/en/repositories/creating-and-managing-repositories/transferring-a-repository
One unresolved report of a repo's numeric id changing (likely delete and recreate). UNVERIFIED. https://github.com/orgs/community/discussions/29784

**GitLab.** REST `id` is unique across all projects; `iid` is unique within a project. GraphQL uses global IDs `gid://gitlab/Issue/123`.
https://docs.gitlab.com/api/rest/ , https://docs.gitlab.com/api/graphql/

**Azure DevOps.** `pullRequestId` is an int32 unique per organization. Repos and projects are GUIDs. Canonical `artifactId` is `vstfs:///Git/PullRequestId/{projectId}/{repositoryId}/{pullRequestId}`.
https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-requests/get-pull-request-by-id?view=azure-devops-rest-7.1

**Gitea.** Global DB `id` plus per-repo `number`.
https://docs.gitea.com/api/1.25/operations/repo-get-pull-request/

## 3. Migration options

| Crate | Version | Mechanism |
|---|---|---|
| rusqlite_migration | 2.6.0 (2026-05-28), 4.1M downloads | Inline SQL or directory; version in `PRAGMA user_version`; no table; tracks rusqlite MSRV. https://github.com/cljoly/rusqlite_migration |
| refinery | 0.9.2 (2026-06-10), 10.3M downloads | `V1__name.sql` files; creates `refinery_schema_history`; rusqlite feature. Pinned rusqlite version UNVERIFIED. https://github.com/rust-db/refinery |
| hand-rolled | n/a | `PRAGMA user_version` is one header integer. Zed adds a text-diff guard. |

`user_version` is one integer read on cold start but cannot detect edited migrations. refinery's table can, at the cost of a table and driver coupling.

## 4. FTS5 facts

Source: https://www.sqlite.org/fts5.html unless noted.
- Contentless tables (`content=''`) do not support UPDATE or DELETE; deletion needs the `'delete'` command with the exact stored values.
- `contentless_delete=1` (SQLite 3.43.0) supports DELETE, `INSERT OR REPLACE` and full-row UPDATE.
- External-content tables (`content='t1', content_rowid='a'`) index only; values come from the source table. The docs give the canonical `AFTER INSERT/DELETE/UPDATE` trigger trio.
- Tokenizer: `unicode61 remove_diacritics 2`; `tokenchars '-_'` keeps identifiers whole.
- `prefix='2 3'` speeds `foo*` queries.
- Ranking: `bm25(ft, 10.0, 5.0)` weights columns left to right; persist with `INSERT INTO ft(ft, rank) VALUES('rank', 'bm25(10.0, 5.0)')`.
- rusqlite 0.40.2 (2026-08-08) bundles SQLite 3.53.2 with `SQLITE_ENABLE_FTS5`, `SQLITE_ENABLE_JSON1`, `SQLITE_DEFAULT_FOREIGN_KEYS=1`, `SQLITE_THREADSAFE=1`.
https://raw.githubusercontent.com/rusqlite/rusqlite/v0.40.2/libsqlite3-sys/sqlite3/sqlite3.h
https://raw.githubusercontent.com/rusqlite/rusqlite/master/libsqlite3-sys/build.rs

## 5. Pragmas

- `journal_mode=WAL` is persistent in the file. `synchronous=NORMAL` in WAL is consistent but not durable across power loss; "the best balance for most applications". https://www.sqlite.org/pragma.html
- `foreign_keys` is per connection; set it explicitly even though the bundled build defaults it on.
- `busy_timeout` does not help a deferred transaction that upgrades from read to write; it fails at once with SQLITE_BUSY. Use `BEGIN IMMEDIATE` (`TransactionBehavior::Immediate`) for writers. https://berthub.eu/articles/posts/a-brief-post-on-sqlite3-database-locked-despite-timeout/
- `PRAGMA optimize=0x10002` on open, `PRAGMA optimize` periodically.
- 2026 guidance: WAL, NORMAL, `busy_timeout=5000`, `foreign_keys=ON`, `cache_size=-64000`, `mmap_size=256MB`, `temp_store=MEMORY`. https://oneuptime.com/blog/post/2026-02-02-sqlite-production-setup/view
- `STRICT` tables and `analysis_limit=400` with `optimize`. https://cj.rs/blog/sqlite-pragma-cheatsheet-for-performance-and-consistency/

## 6. Recent writing

- Greptile, "Every GitHub object has two IDs" (Jan 2026): web URLs need database ids, GraphQL needs node ids, store both. https://www.greptile.com/blog/github-ids
- gitcrawl (2026) mirrors GitHub issues and PRs into local SQLite with incremental sync. https://github.com/openclaw/gitcrawl
- Prefixed typed IDs (`pr_…`) as the API norm. https://clerk.com/blog/generating-sortable-stripe-like-ids-with-segment-ksuids
- SWHID (ISO/IEC 18670, 2025): versioned, typed, opaque scheme `swh:<version>:<type>:<id>`. https://www.softwareheritage.org/2025/07/31/why-we-need-better-software-identification/
- No 2025–2026 writing on ID design for multi-host code-review tools was found.

## Conclusions

1. Public ID: versioned, typed, host-scoped, opaque string. Candidate: `pr:gh:<repo_db_id>:<pr_db_id>`. Freeze the grammar at 1.0. Never embed `owner/name` or `number`.
2. Store all three host keys per row: numeric `host_id`, `host_node_id`, and `number`/`iid`. Unique index on `(host, host_id)`.
3. Always send `X-Github-Next-Global-ID: 1`. Store node IDs opaquely.
4. `repos` keyed by host plus numeric repo id. `full_name` is a mutable attribute.
5. Use an external-content FTS5 table over the stored text, not contentless. Trigger trio, `unicode61 remove_diacritics 2 tokenchars '-_'`, `prefix='2 3'`, persisted bm25 weights (title 5, body 1, comments 1).
6. Timestamps as INTEGER Unix milliseconds in `STRICT` tables. Keep host `updated_at` verbatim as the sync watermark.
7. Migrations with rusqlite_migration (`user_version`). Run `PRAGMA foreign_key_check` after migration.
8. Per-connection setup: WAL, NORMAL, foreign_keys ON, busy_timeout 5000, temp_store MEMORY, cache_size -64000, optimize on open. One writer thread with `Immediate` transactions; readers on separate connections.
9. `sync_state` keyed by `(host, scope, section)` with ETag, cursor, watermark, `last_synced_at`. Soft delete with `deleted_at`.
10. A `"schema": 1` field in JSON output and a test that every exported ID round-trips through the parser.
