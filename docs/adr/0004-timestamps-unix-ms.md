# 0004. Timestamps as INTEGER Unix milliseconds

Date: 2026-09-24
Status: Accepted

## Context
Every cached row needs times: created, updated, last synced. The sync worker
also needs the host's own `updated_at` to use as a watermark. The brief
requires UTC timestamps everywhere.

## Decision
Store times as INTEGER Unix milliseconds, UTC, in STRICT tables. Keep the
host's timestamp string verbatim in a separate column where it serves as a
sync watermark, and send it back to the host unchanged.

## Why
- Integers sort and compare fast and index small. STRICT tables reject a
  wrong type at insert time.
- Hosts give second precision. Nanoseconds (atuin's choice, needed to order
  shell commands in the same millisecond) add nothing for us.
- ISO 8601 text is readable but about three times wider and easy to store in
  mixed formats.
- A parsed and re-formatted watermark can drift from what the host expects.
  The verbatim string cannot.

Details: `docs/research/engineering/01-schema-and-stable-ids.md`.

## Consequences
- Conversion to local time happens only in the front-ends, at render time.
- Each synced table has both `updated_at_ms INTEGER` and, where needed, a
  `host_updated_at TEXT` column.
