//! Core: state, cache (SQLite), sync, providers and the command grammar.
//!
//! Every front-end (TUI, CLI, MCP) goes through this crate. Providers are the
//! only code that talks to a host. See `docs/handoff-brief.md`.
