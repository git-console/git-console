# 0026. GitHub's query language moves behind the provider

Date: 2026-10-02
Status: Proposed. Nothing to build until a second host (NEX-9 decides
when). Written so the move is planned (NEX-58, item 5).

## Context
Core speaks GitHub's search language:
- `session::Section` adds `is:pr` and `sort:updated-desc` to every query
  (`crates/core/src/session/mod.rs`, `normalize` and `search_query`).
- The default sections and `:next`'s three searches are GitHub queries
  (`review-requested:@me`, `author:@me`, `reviewed-by:@me -author:@me`;
  since NEX-372 the third is `(commenter:@me OR reviewed-by:@me)
  -author:@me`).
- `Provider::search_prs` takes that raw string.
- Some words for users name GitHub: `error.rs` points at
  githubstatus.com; `review.rs` and `merge.rs` say "GitHub".

A second host (GitLab through the stdio protocol, GitHub Enterprise
Server, Gitea) speaks another language. It would have to parse GitHub's.

## Decision
When a second host comes, core asks the provider for queries by kind:
`Provider::section_query(kind)` for the built-in kinds (needs my review,
mine, involved, reviewed by me), and the provider adds what its search
needs (`is:pr`, the sort). A configured `[[sections]] query` stays the
host's own language, passed through as now. Words that name a host come
from the provider (`Provider::name`, its status page).

## Why
- Core keeps one meaning per section kind; each host maps it.
- A configured query is written for one host by its user; translating
  it would guess.
- Doing it now would add an abstraction with one user: not before NEX-9
  decides when a second host comes.

## Consequences
- The cache key of a built-in section changes for that host (its
  normalized query differs): its rows start afresh, as with a changed
  query today.
- `:next`'s reasons stay host-neutral; only the queries move.
- Until then, new code must not add more GitHub syntax to core than it
  needs: put it next to the existing places named above.
