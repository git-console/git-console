//! Shared types and stable IDs used by core and all front-ends.
//!
//! IDs follow ADR 0006: a frozen, typed, host-scoped `id` that survives repo
//! renames and transfers, and a readable `ref` for display. IDs name objects,
//! never viewers, so they carry no account (ADR 0010).

pub mod id;
pub mod state;

pub use id::{AccountId, Host, IdError, IssueId, IssueRef, PrId, PrRef, is_oid};
pub use state::{AuthorKind, CiState, IssueState, Mergeable, PrState, ReviewDecision};
