# MCP work limits: follow-up to the system review

Date: 2026-11-04. Base: `e291f31c`.
Source review: [PR 390](https://github.com/torbenlabs97/next-gen-tui/pull/390),
finding S1. The founder asked to tackle high-value findings without a
separate Linear issue for this review work.

## Conclusions

Bound admitted MCP commands and honour read cancellation. The prior
message and result caps did not bound simultaneous CLI calls. Keep an
admitted write running after cancellation, with its capacity slot held.
The user-facing contract is in [the CLI spec](../../specs/cli.md).

The limit is eight active tool calls per process. This permits small
parallel read batches and refuses larger bursts before they reach the
CLI. Eight is a conservative starting bound, not an optimum derived from
real workload throughput. There is no queue behind the limit.

## Evidence and tests

`crates/mcp/src/service_tests.rs` runs the real rmcp server through a
JSON-RPC byte stream. The fake CLI runners wait on an explicit gate; start
and drop signals prove when work begins and ends. No account or network
access is needed. Five-second timeouts detect a missing response; they are
not performance measurements.

- A burst sends 64 calls while the first eight runners wait. The fixed
  server rejects the remaining 56 before running them. After the first
  eight finish, it accepts another call.
- With all slots occupied, cancelling one read drops its runner and lets
  another call start before the other reads finish.
- Cancelling a send retains its runner and slot. A further call is refused
  until work finishes. The server then accepts new work.

Against the unfixed server, all three tests executed and failed: excess
calls waited instead of returning a refusal, and the cancelled read kept
running. After the fix, the MCP library's 21 tests passed. A separate
mutation made sends take the read-cancellation path; the write test
executed and failed. The saved implementation was restored afterward.

These tests prove admission and cancellation behavior. They do not measure
RSS under sustained load or bound every SDK task and transport buffer.
Dropping a future also cannot stop a disk or CPU job that already runs.
The core cache keeps each committed logical change transactional.

## Validation

`cargo fmt --all --check`, workspace Clippy with all targets and
`-D warnings`, and `cargo shear` passed. The full
`cargo test --workspace --locked --no-fail-fast` run exited 0: all executed
tests passed, including 815 core, 25 debug terminal, 21 MCP and 727 render
tests. The final MCP-only Clippy and test rerun also passed after the
write-completion assertion was strengthened. Ignored tests are not covered;
the 43 frame-budget tests require a release build and were not run here.
No UI code changed. No live host write was sent.

## Cancellation and writes

rmcp 3.7.0 removes a cancelled legacy request from its response map. It
then discards the response even if the handler completes. Holding a write's
slot prevents cancellation from creating capacity while that write still
runs. It cannot guarantee delivery to a client that cancelled the request.
A client must check host state before retrying a cancelled write.

The protocol permits a receiver to ignore cancellation when work cannot be
cancelled. It also tells clients to ignore responses that arrive after
cancellation. [MCP cancellation contract](https://modelcontextprotocol.io/specification/2025-11-25/basic/utilities/cancellation)
The handler observes the SDK token; the transport tests cover the legacy
handshake and request-cancellation path. They do not claim coverage of
modern subscription cancellation or task cancellation.

## Next performance work

The preview finding needs a wider trace than the report gave it.
`Command::Preview` awaits `send_preview`, but the session also awaits
`due_ms` at the end of a loop iteration. `due_ms` reads the shared schedule
from the cache. Moving only the preview read to a pending future would
leave this other cache wait in place. Measure the whole selection path
before changing it. No preview or syntax-worker fix is included here.

Follow-up: [report 44](44-preview-dispatch.md) reproduces both waits and
records the change that lets command dispatch continue during them.
