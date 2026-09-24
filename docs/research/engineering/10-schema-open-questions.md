# Schema spec: open questions

Date: 2026-09-24. For NEX-10. Builds on `01-schema-and-stable-ids.md` and
`06-human-readable-ids.md`.

## 1. PRs that leave a view

- GitHub Desktop hard-deletes merged and closed PRs. https://github.com/desktop/desktop/blob/development/app/src/lib/stores/pull-request-store.ts
- Octobox keeps a per-user membership row (`notifications`, with archived and muted state) pointing to a shared `subjects` row; a subject is destroyed when nothing references it. https://raw.githubusercontent.com/octobox/octobox/master/db/schema.rb
- notmuch: views are tag queries; leaving a view removes a tag, not the message. https://github.com/notmuch/notmuch/blob/master/doc/man1/notmuch-new.rst
- aerc: header cache with age-based eviction (`cache-max-age`, default 720 h).
- atuin: soft delete (`deleted_at`), needed to sync deletes between devices. We never sync outward.
- VS Code GitHub PRs and gh-dash keep lists in memory only.

Evaluation:
- Hard delete loses the "merged since you looked" transition that P1 needs.
- `deleted_at` mixes "not in my query" with "gone on the host", and every query must filter it.
- Split the PR row from section membership (Octobox, notmuch). `first_seen_ms` per membership gives "new in this section since you looked".
- A PR in no section is not polled. Any view of it must show fetch age or refresh on open (ADR 0007 "PR on screen").
- Remove membership only after every page of a section fetch succeeded and `incomplete_results` is false. Search returns at most 1,000 results. https://docs.github.com/en/rest/search/search
- Retention: PRs in no section are deleted N days after last fetch or open. About 10k PRs at 1–2 KB text is tens of MB (estimate).

## 2. Scoping by account

- gh supports several accounts per host; `gh auth switch` changes the active one. https://cli.github.com/manual/gh_auth_switch
- gh's HTTP cache key hashes the `Authorization` header, so accounts never share entries. https://github.com/cli/go-gh/blob/trunk/pkg/api/cache.go
- rootle's cache has no host or account scope (from source).
- Risk of one shared DB with an `account_id` column: one missing `WHERE` shows private work rows under a personal account. FTS `MATCH` spans all rows, so search is the likely leak.
- Recommendation: one cache file per (host, numeric user ID from `GET /user`). Isolation by file layout. Logins can be renamed; the numeric ID cannot.

## 3. File location

- `dirs` 7.0.0 (2026-09): macOS cache is `~/Library/Caches`, no state dir. `directories` 6.0.0: last release 2025-01. `etcetera` 0.11.0: XDG everywhere except Windows ("used by most CLI tools") or native.
- XDG on macOS: gh (`~/.cache/gh`, `~/.local/state/gh`, override `GH_CONFIG_DIR`), atuin, helix, yazi, rootle, aerc.
- `~/Library/Application Support`: k9s, lazygit. Users complain about `~/Library` for CLI tools. https://github.com/jesseduffield/lazygit/issues/1341
- Apple: Caches "can be regenerated", may be purged, not backed up; state belongs elsewhere. https://developer.apple.com/library/archive/documentation/FileManagement/Conceptual/FileSystemProgrammingGuide/MacOSXDirectories/MacOSXDirectories.html
- Split files: `cache.db` (rebuildable) and `state.db` (read markers, snooze; P1). With ATTACH in WAL mode a transaction is atomic per file, not across files. https://www.sqlite.org/lang_attach.html
- XDG resolution is about 20 lines; no dependency needed.

## 4. Permissions and encryption

- SQLite creates files 0644 minus umask; WAL and journal copy the main file's mode. https://github.com/sqlite/sqlite/blob/master/src/os_unix.c
- atuin sets 0600 on its session DB; gh writes config 0600, cache files 0600 in a 0755 directory.
- Recommendation: directories 0700; create the DB file 0600 before opening so WAL inherits it; check on every open.
- No encryption at rest: anyone who can read the file runs as the user and can already run `gh auth token`. Disk encryption covers a lost laptop. SQLCipher adds a C dependency and a key next to the token.
- FTS5 keeps deleted text until merges unless `secure-delete`; deleting an account's directory removes it.

## 5. Schema versioning

- GitHub Desktop clears its PR tables on schema change and re-seeds from the API. https://github.com/desktop/desktop/blob/development/app/src/lib/databases/pull-request-database.ts
- `cache.db` may drop and rebuild on an incompatible version. `state.db` always migrates forward. State keys on the stable text ID, never on the cache's integer key.

## 6. M1 columns

- Search item: `title`, `body`, `user.login`, `user.type`, `state`, `draft`, `labels[]`, `comments`, `created_at`, `updated_at`, `pull_request.merged_at`.
- GraphQL batch: `reviewDecision`, `statusCheckRollup.state`, `headRefOid`.
- gh-dash fetches the same core plus `labels(first: 6)` and additions/deletions. https://github.com/dlvhdr/gh-dash/blob/main/internal/data/prapi.go
- M1: labels as a JSON column; author as `author_login` plus `author_is_bot`. A drop-and-rebuild cache makes a later `labels` table cheap.

## 7. SQLite details

- STRICT allows INT, INTEGER, REAL, TEXT, BLOB, ANY; JSON as `TEXT CHECK (json_valid(x))`. https://www.sqlite.org/stricttables.html
- WITHOUT ROWID for composite or text keys with small rows (membership, meta, sync_state). https://www.sqlite.org/withoutrowid.html
- External-content FTS5 reads by `content_rowid`; VACUUM can renumber implicit rowids, so `pull_requests` needs an explicit `pk INTEGER PRIMARY KEY` (local only). https://www.sqlite.org/lang_vacuum.html
- External-content tables do not support REPLACE; use `INSERT … ON CONFLICT DO UPDATE`. https://www.sqlite.org/fts5.html
- `UPDATE OF col` triggers fire when the column is in SET even if unchanged; add `WHEN old.title IS NOT new.title OR old.body IS NOT new.body`. https://www.sqlite.org/lang_createtrigger.html

## Conclusions

The M1 DDL, file layout and rules go into `docs/specs/cache-schema.md`
(NEX-10). Founder decisions: retention N, one account per view or unified,
gh's active account or an `--account` flag, macOS `~/.cache` or
`~/Library/Caches`, and accepting no encryption at rest.
