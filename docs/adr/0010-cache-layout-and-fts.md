# 0010. Cache per account, membership model, external-content FTS

Date: 2026-09-24
Status: Accepted 2026-09-24 (founder: paths, encryption, account contexts). Amended 2026-09-30 (NEX-32): two search indexes, see the note before "Consequences".
Supersedes the FTS part of 0002.

## Context
The cache holds private-repo text for one or more GitHub accounts. PRs enter
and leave saved sections all the time. ADR 0002 named a contentless FTS5
table; later research found that external-content fits better.

## Decision
- One `cache.db` per (host, numeric user ID), under XDG cache on Linux and
  macOS and `%LOCALAPPDATA%` on Windows. Directories 0700, files 0600.
- Separate `state.db` for local-only state from P1. The cache may be dropped
  and rebuilt; state only migrates forward.
- PR rows are separate from section membership (`section_members`). Leaving
  a section removes membership, not the PR. PRs in no section are deleted
  after 30 days without a fetch or open.
- FTS5 external-content table over `pull_requests`, with an explicit
  `pk INTEGER PRIMARY KEY` as rowid and triggers that fire only on real
  text changes. Upsert only, never REPLACE.
- No encryption at rest.
- Accounts are k9s-style contexts: one active per session, pinned at start,
  switched in the app with `:ctx`, never by following gh's global switch.
  The CLI takes `--account`; MCP binds to one account at launch. Stable IDs
  stay account-free; results carry an `account` field. A read-only
  cross-account view is deferred until demand appears.

## Why
- A shared file with an account column leaks work data into a personal view
  after one missing filter; FTS `MATCH` makes that likely. gh isolates
  accounts by keying its cache on the token.
- GitHub Desktop hard-deletes and loses "merged since you looked". Octobox
  and notmuch split item from membership, which gives "new in this section"
  for free.
- External-content avoids storing text twice and supports normal deletes.
- XDG on macOS matches gh, atuin, helix and yazi; Apple's Caches folder may be
  purged and is not for state.
- Switching demand outweighs unified-view demand about 50 to 100 times
  (gh #326, Desktop #3707 vs Octobox #250, gh-dash #737). The top pain is the
  wrong account used silently. k9s, Slack and Linear switch; only Gitify
  merges, and it groups by account.
- Joining a personal account (untrusted public text) with a work account
  (private data) in one agent session is the lethal trifecta.
- Encryption adds a C dependency and a key next to the token, with no gain
  against an attacker who already runs as the user.

Details: `docs/research/engineering/10-schema-open-questions.md`,
`docs/research/engineering/12-multiple-accounts.md`,
`docs/specs/cache-schema.md`.

## Amended 2026-09-30 (NEX-32): two search indexes
- The founder chose two FTS5 tables over the same rows: `pr_fts`
  (unicode61, now splitting on `-` and `_`) for words, prefixes and
  ranking, and `pr_trigram` for text inside words. Trigram alone finds
  nothing under 3 characters (`gh`, `ci`); words alone miss `token` in
  `accessToken`. Measured on 10,000 PRs of real cli/cli text: index 28 MB
  for words, 84 MB for trigrams; every query under 5 ms.
- FTS5 `secure-delete` is off: a prune rewrites both indexes instead
  (`docs/specs/cache-schema.md`). The indexes' tables carry no planner
  statistics.

## Consequences
- Removing an account means deleting its directories.
- A cross-account view, if ever wanted, needs a read-only ATTACH and a visible
  account marker per row.
- SECURITY.md documents the file locations, modes and the no-encryption choice.
