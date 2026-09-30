# 0025. schemars for the record schema and its drift gate

Date: 2026-09-30
Status: Accepted 2026-09-30. The founder chose typed records with a
derived schema over a hand-kept one in NEX-82; this ADR picks the crate.

## Context
Agents read ngt's records (`activity`, `landed`, `search`, `next`,
`pr status`, `ci rerun`, `sync`). Field names are additive-only after 1.0
(brief, non-negotiables). Until NEX-82 the records were built with
`serde_json::json!` in `crates/core/src/agent.rs`, and the only statement
of their shape was prose (`skills/ngt/references/records.md`) and a few
golden tests. Nothing stopped a renamed field, and an agent could not ask
ngt for the shape.

NEX-82 asks for `ngt schema [command]`, the JSON Schema of the records,
and a CI gate that fails on a removed or renamed field. GitHub's MCP
server does the same for its tools: it snapshots each tool's schema and
fails CI on a change (`internal/toolsnaps`).

## Decision
Depend on `schemars` 1.2.2 in `crates/core`, with
`default-features = false, features = ["derive", "std"]`.

- The records are types (`crates/core/src/records.rs`): one enum per
  command, tagged by `type`, with a struct per record. "A value or
  `unknown`" and the other mixed fields are untagged enums, so the JSON
  is what it was.
- The builders in `agent.rs` keep their signatures and return
  `serde_json::to_value(record)`. `Value` sorts keys, so the bytes do not
  depend on the field order. A golden of every record shape
  (`agent::golden`) was recorded before the change and passed unchanged
  after it.
- The schema is JSON Schema 2020-12, from `SchemaSettings::draft2020_12()
  .for_serialize()`: it describes the output.
- `docs/specs/schema.json` is what `ngt schema` prints. The gate
  (`records::tests::the_schema_file_is_current_and_only_grows`) turns
  both documents into `path: type` and `path = value` lines, with `$ref`s
  resolved and each path named by its record. A line that disappears (a
  removed or renamed field, a narrowed type, a dropped value) fails, also
  with `UPDATE_SCHEMA=1`. A schema that only grew fails until
  `UPDATE_SCHEMA=1` records it, so every change shows in review.
- Never turn on schemars' `preserve_order`: it turns on serde_json's, and
  every record would print its keys in field order instead of sorted.

What it adds to the build (new in `Cargo.lock`): `schemars` and
`schemars_derive` 1.2.2 (MIT), `serde_derive_internals` 0.30.0,
`dyn-clone` 1.0.20, `ref-cast` and `ref-cast-impl` 1.0.27 (MIT or
Apache-2.0). `serde`, `serde_json`, `syn`, `quote` and `proc-macro2` were
already in the lock. cargo-deny passes.

## Why
- schemars is the common crate for JSON Schema from serde types,
  maintained (1.2.2, 2026-07-27), MIT, and follows serde's attributes:
  `tag`, `untagged`, `rename`, `skip_serializing_if`.
- A hand-kept schema drifts from the code unless a test validates every
  record against it, and that needs a validator crate, a larger
  dependency than a derive.
- Snapshots of example records alone (the old goldens) do not describe
  optional fields and give agents nothing to ask for.

## Consequences
- A new record field is a field on a struct: the compiler asks for it in
  every builder, and the gate asks for `UPDATE_SCHEMA=1`.
- `agent::row_fields` (the `--fields` names) is checked against the
  schema (`the_fields_lists_match_the_row_records`).
- Generic types get numbered names in `$defs` (`OrUnknown2`). They are
  resolved before the gate compares, so a new generic use does not fail
  it; agents should follow `$ref`s, not the names.
