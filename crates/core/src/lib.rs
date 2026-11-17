//! Core: state, cache, sync, providers and the command grammar.
//!
//! Every front-end (TUI, CLI, MCP) goes through this crate. Providers are the
//! only code that talks to a host. See `docs/handoff-brief.md`.

pub mod account;
pub mod accounts;
pub mod agent;
pub mod alert;
pub mod cache;
pub mod changes;
pub mod checks;
pub mod child;
pub mod ci;
pub mod ci_log;
pub mod clip;
pub mod complete;
pub mod config;
pub mod context;
pub mod diff;
pub mod doctor;
pub mod drift;
pub mod error;
pub mod events;
pub mod failures;
pub mod files;
pub mod filter;
pub mod grammar;
pub mod history;
pub mod issue_records;
pub mod issue_writes;
pub mod issues;
pub mod journey;
pub mod landed;
pub mod life;
pub mod links;
pub mod local_repo;
pub mod markdown;
pub mod merge;
pub mod next;
pub mod origin;
pub mod overlap;
pub mod paths;
pub mod plan;
pub mod prefs;
pub mod provider;
pub mod records;
pub mod rerun;
pub mod review;
pub mod scope;
pub mod search;
pub mod seen;
pub mod session;
pub mod skill;
pub mod sort;
pub mod stack;
pub mod syntax;
pub mod text;
pub mod threads;
pub mod time;
pub mod timing;
pub mod update;
pub mod verify;
pub mod watch;
pub mod web;
pub mod writes;
pub mod xray;

pub use error::{Error, ErrorCode, Result};
