# 0002. rusqlite with SQLite in WAL mode and FTS5

Date: 2026-09-20
Status: Accepted. FTS table type superseded by 0010 (external-content, not contentless).

## Context
Navigation must never wait on the network. Search over titles, bodies,
comments and commit messages must be instant and work offline.

## Decision
Store all host data in one local SQLite database through rusqlite with the
bundled SQLite, in WAL mode, with an FTS5 contentless table kept in sync by
triggers (unicode61 tokenizer, BM25 ranking). The cache is the source of truth
for rendering. Network only updates the cache. Database work runs on
`spawn_blocking`.

## Why
- SQLite is embedded, zero-setup and fast enough for tens of thousands of rows.
- FTS5 gives full-text search with ranking without a second index.
- rusqlite is synchronous and simple. sqlx adds an async layer we do not need
  for a local file.
- Tantivy is the escalation path if FTS5 limits ever bite. Not expected for v1.

## Consequences
- Every row carries a host discriminator and a stable ID (schema and ID scheme
  are an open engineering question that blocks M1).
- Write paths must keep the FTS index consistent; triggers do this.
- Schema migrations are versioned from the first release.
