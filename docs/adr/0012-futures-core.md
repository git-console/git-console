# 0012. futures-core to read crossterm's event stream

Date: 2026-09-24
Status: Accepted 2026-09-24 by the founder (NEX-13)

## Context
The TUI main loop waits on terminal input, worker results, frame deadlines
and signals in one `tokio::select!`. crossterm's `EventStream` gives terminal
input as a `futures_core::Stream`. To poll a `Stream` we must name the trait:
tokio's own stream helpers live in `tokio-stream`, and the usual `next()`
helper lives in `futures-util`.

## Decision
Depend on `futures-core` (`default-features = false`, feature `std`) in
`crates/tui` only. Poll the stream with
`std::future::poll_fn(|cx| Pin::new(&mut stream).poll_next(cx))`.

## Why
- crossterm's `event-stream` feature already pulls in `futures-core`, so the
  build graph gets no new crate. `cargo tree -d` shows no new duplicate from
  it (the only new duplicate in NEX-13 is `hashbrown` 0.16 and 0.17, from
  ratatui).
- `futures-util` (0.3.34, no default features) adds itself and
  `futures-task` for one `next()` call. `tokio-stream` adds itself for the
  same call.
- `futures-core` has no dependencies and no build script. The rust-lang
  `futures-rs` team maintains it.

## Consequences
- The loop code writes the `poll_fn` line itself instead of `stream.next()`.
- If we later need stream combinators, `futures-util` needs its own ADR.
- ratatui uses `default-features = false` with only `crossterm` and
  `layout-cache` (the TUI draws its own widgets). This narrows the ADR 0011
  line; the workspace `Cargo.toml` is the source of truth.
