# Cache schema (M1)

Status: Accepted 2026-09-24 (ADR 0010).
Decisions: ADRs 0004, 0006, 0007, 0010. Research: `docs/research/engineering/10-schema-open-questions.md`.

## Files and scoping

- One cache per GitHub account: `<cache-dir>/gic/<host>/<user_db_id>/cache.db`.
  `user_db_id` is the numeric ID from `GET /user`. Logins can change; the ID cannot.
- Isolation comes from the file layout. No query needs an account filter, so a
  work account's private rows can never appear under a personal account.
- Local-only state (seen hunks, snoozes, view choices) lives in small
  files in the state directory, one per account and kind, never in the
  cache ("State files" below). No `state.db` came.
- Directories: XDG on Linux and macOS, `%LOCALAPPDATA%` on Windows.

| | Linux and macOS | Windows |
|---|---|---|
| cache | `${XDG_CACHE_HOME:-~/.cache}/gic` | `%LOCALAPPDATA%\gic\cache` |
| state and logs | `${XDG_STATE_HOME:-~/.local/state}/gic` | `%LOCALAPPDATA%\gic\state` |
| config | `${XDG_CONFIG_HOME:-~/.config}/gic` | `%APPDATA%\gic` |

  Overrides: `GIC_CACHE_DIR`, `GIC_STATE_DIR`, `GIC_CONFIG_DIR`.
- Permissions: Git Console creates its directories 0700; a directory that exists
  already keeps its mode (the files in it are 0600). The DB file is created 0600 before SQLite opens
  it, so the WAL and SHM files inherit the mode. The mode is checked on every open.
- No encryption at rest. Anyone who can read the file runs as the user and can
  already run `gh auth token`. Disk encryption covers a lost laptop.

## State files

Local state that the host cannot give back lives in small files in the
state directory, one per account.
`crates/core/src/paths.rs` holds the rules for each of them.

- Name: `<kind>/<host>-<user_db_id>` (`.json` for seen, prefs and
  snoozes), from `paths::account_name`. The cache directory uses
  `paths::host_name`. Each ASCII letter, digit, `.`, `-` and `_` of the
  host stays; every other character becomes `_`, and so does a leading
  `.`. A port's `:` is `_` (`ghe.corp_8443-7.json`): on NTFS, `a:b`
  names a stream, not a file. Every file has used this name since it
  came, so no file needs a move. `Host::parse` refuses `/`, `\` and a
  leading `.`, and the name rule is a second wall: a host never puts a
  separator or a parent directory into a path.
- Write: `paths::write_private`. The text goes to a new file beside the
  target, `<file>.<pid>.<random>.tmp`, created only if no file has the
  name, 0600 on Unix. Git Console flushes it to the disk (`sync_all`), renames
  it over the target, and flushes the directory on Unix. A reader sees
  the old file or the new one, never half of one. A failed write removes
  its temporary file. A directory flush that fails after the rename is
  logged, and the write counts as done: the text is saved.
- Lock: every read, change and write of one file holds an advisory lock
  on `<file>.lock` (0600), never on the data file, so a reader never
  waits (`paths::locked`, std `File::try_lock`). Two Git Console windows on one
  account take turns. A writer tries again for 2 s (`paths::LOCK_WAIT`),
  then fails with "another Git Console window holds <file>: try again"; the
  session logs it, and a snooze or theme says it in the view. A file
  system with no locks (FUSE, NFS without lockd) writes without one,
  logged once per run.
- Read: a change reads the file again under the lock
  (`paths::read_to_change`). A file that cannot be read (`EIO`, too many
  open files) stops the change, and nothing is written over it. A file
  that does not parse is kept beside it as `<file>.bad-<ms>`, and the
  change starts from empty, as every view already read it: no byte is
  lost, and the feature goes on working. The writes run on the blocking
  pool, never on the render path. In one process, the session still
  awaits each write before the next, and keeps its theme-write lock: a
  held lock can stop the session's other work for 2 s at most.
- Merge: each change reads the file again under the lock and changes
  only its own keys, so another window's change in between stays:

| File | Rule |
|---|---|
| `seen/` | Per PR, per hunk: a save sends the diff's head, all its hunks and the ones seen, and the file keeps (stored ∩ the diff's hunks) ∪ seen. Two windows on one PR keep both's marks. A hunk a push replaced goes, but only in a save at the head the user opened last (`looked`): a window still on an older head keeps the newer head's marks. The diff has no unmark. Other PRs' entries stay. |
| `snoozes/` | Per PR: a snooze or a wake sets or drops only its PR. A wake that `:next` found drops a snooze only while it holds the fingerprint it woke from; one taken again since stays. |
| `prefs/` | Per choice: a change sets one choice (one section's order, one switch). Choices another window set stay. |
| `history/` | Per line: an added line goes to the end of the file as it is now. |
| `looked/`, `looked-landed/` | Per repo: a save moves only the marks of its repos, and a mark with a lower cursor of the same cache does not replace a later one. A look in another cache (a rebuild) replaces every mark. A file that cannot be read stops the save; a broken one reads as no marks and is replaced. |
| `sent-plans/` | Per plan: a send stores its plan ID before it goes out, and how it went after. A plan another process stored in between stops the send. It holds plan IDs, times and outcomes, no text; 30 days, at most 1,000. |
| `config.toml` | Per key: `:theme` writes only the `[ui]` keys it changed (ADR 0031), under `<file>.lock` beside the file a symlink resolves to, so a link and its target share one lock. A read-only file or folder is refused before the lock. |

  `last_account`, `update-check.json` and `last-run.json` hold one value
  each and are written whole, the last write wins; they get the same
  safe write.

## Accounts

Research: `docs/research/engineering/12-multiple-accounts.md`.

- A **context** is one account on one host (`login@host`, keyed by host and
  numeric user ID). One context is active per session, as in k9s.
- First run picks gh's active account for the host. No config needed.
- Later sessions use the last session's host; gh's active account there picks
  the login. The first frame shows the last account's cache. If the account
  is now another one, the header shows `login@host (was old@host)`, every view
  of the old account closes, and the new account's cache shows before its
  first sync. This check runs only at session start, never mid-session
  (founder, 2026-09-25).
- `:ctx` lists every account known to `gh auth` with its last sync age and
  cached review count (read from each cache file, no network). `:ctx <login@host>`
  switches. Switching never changes gh's own active account; the token comes
  from `gh auth token --user <login>`.
- The account is pinned at session start. If gh's active account changes while
  the TUI runs, show a notice ("gh now uses X. `:ctx X` to switch"). Never switch
  silently.
- The header shows `login@host` where it tells accounts apart
  (`design.md`, "Layout"). Optional colour per context in config.
- CLI: `--account login@host` and `GIC_ACCOUNT`; default is gh's active account
  for the target host. Every JSON result carries an `account` field.
- MCP: the server binds to one account at launch and no tool can switch or read
  across accounts.
- Deferred to P1 or later, only if demand appears: a read-only `:ctx all` view of
  the review queue, grouped by account.

Design rules that keep the later step open:
1. Stable IDs stay account-free. `proto` gets an `AccountId { host, user_db_id }`.
2. Core APIs take an explicit context; no global "current account"; several
   caches may be open at once.
3. `meta` stores the login and the token's scope list (`scopes`). A change
   clears the cache, because the same account can see different data with a
   different token (SAML SSO authorization).
4. List sort keys compare across files (`updated_at_ms`), so a merged view is a
   k-way merge.
5. The ref resolver takes a context and errors with a hint when a host has
   several accounts and none is given.

## Connection

- Two threads, each with its own connection (ADR 0029). The
  writer thread owns the read-write connection and runs every `call`;
  writes use `BEGIN IMMEDIATE`. The reader thread owns a `query_only`
  connection and runs every `read`. Callers send closures over a channel
  and get replies on a oneshot. In WAL mode a read never waits for a write
  and sees what the last finished write committed. The reader holds a gate
  shared for each job, and emptying the WAL takes the gate
  whole, so no read of this process holds a snapshot then. The gate is
  fair (`WalGate`): the writer waits only for the read that runs,
  and reads that come after it wait for the checkpoint (under 1 ms
  median); with std's lock, reads one after another kept it out for
  seconds. The writer
  closes last, after the reader: the last close folds the WAL into the
  file. Opening a PR marks it opened in a write of its own, not awaited:
  the PR shows from the reader at once.
- A migration reads the applied steps (`user_version`) inside its
  `BEGIN IMMEDIATE` transaction. Two processes can open an old cache at
  once: the second waits for the first one's lock, then finds the steps
  applied and runs none again.
- Pragmas on open: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`,
  `temp_store=MEMORY`. A lock another process holds is waited for through
  a busy handler (`look_again`): a look every 2 ms for at most 30 s,
  in the log after 5 s. SQLite's `busy_timeout` looks every 100 ms and
  missed the gaps between a burst's pages. After a sync the WAL is copied
  by a passive checkpoint before the truncating one, which holds the write
  lock. Only the commits that stage,
  claim, take back or settle a triage decision are durable ("The viewer's
  decisions" below). After the version and owner
  check, `optimize=0x10002` runs only when the statistics are due: after
  a rebuild or a migration, when the last run (`meta.optimized_at_ms`) is
  a day old or later than a backward clock step allows, when the file
  uses twice the pages it used then (`meta.optimized_pages`, page count
  minus free pages: a rebuild empties the file in place and nothing
  shrinks it; a first sync fills an empty cache), or when `pull_requests`,
  `events` or `landed_commits` took in more rows since Git Console last analyzed
  that table than its `sqlite_stat1` entry counts.
  The inserts are the rowids above the largest one at that analysis
  (`meta.optimized_rowid_<table>`, one index lookup each). A table's
  mark moves only when the run analyzed it, or when it has none yet: a
  daily run where `optimize` analyzes nothing must not move it, or a
  table that grows a little each day is never due. A cache without the
  mark analyzes once. The
  rowid range is not a row count: a PR that stays open keeps its low
  rowid while others come and go. PRs can fill most of the file while
  events or landed commits grow 30 times: statistics from then made
  landed 30 days 26 → 64 ms and the CI board 13 → 34 ms. `optimize`
  analyzes a table only after its rows changed about ten times, so the
  run analyzes a grown table itself (`ANALYZE <table>`); else the rule
  stayed true and every open took the statistics again (6,000 PRs:
  7.8 ms an open against 1.1 ms). Each run analyzes the search indexes
  again, so every open paid 5 to 9 ms before.
- Migrations: `PRAGMA user_version` plus an ordered list of SQL steps and
  `PRAGMA foreign_key_check`, in one transaction (ADR 0011): a broken
  reference rolls the steps back. A current cache runs neither: the check
  reads every table, 185 ms on a cold 44 MB file. The statistics run in
  one transaction too (`optimize`, the forget, the stamp), so no other
  connection loads the search indexes' statistics in between. The owner's
  keys are written only when they differ, so an open takes no write lock.
  Opening a current cache writes nothing
  (`opening_a_current_cache_writes_nothing`). A busy 44 MB cache
  opened in 218 ms from a cold file and 27 ms warm; now 8 ms and 4 ms.
- `cache.db` may be rebuilt on an incompatible version, with the
  `meta.cache_version` key as the check, or for another owner or token scopes.
  A rebuild empties the file in place and never deletes it: one write
  transaction drops every trigger, view and table and applies all steps again
  (`schema::rebuild`). Another process with the file open sees the old or the
  new cache, never a deleted file of its own; SQLite's
  `SQLITE_DBCONFIG_RESET_DATABASE` was not used, because other connections read
  "database disk image is malformed" until the tables exist again.
  `secure_delete` zeroes the freed pages. Commands that fetch nothing
  (`Cache::open_existing`) never create or rebuild a cache: they could not fill
  it again. A cache from a newer Git Console (more schema steps than this build
  knows) is rebuilt too: an older build cannot write the newer tables and rules
  (for example the `events.seq` trigger). Going back to an older Git Console
  therefore empties the cache once; the next syncs fill it again, but events
  older than the host's activity history do not come back. The log says why a
  cache was rebuilt. The TUI says it too: when the session's open
  rebuilt the cache (the preload at start, or the connect), the header shows
  `cache rebuilt for this version; reading GitHub`, or `cache rebuilt for new
  scopes; reading GitHub` after a change of token scopes, until the next key,
  never over a failure. `Cache::rebuilt` carries why; an upgrade or a usual
  open says nothing. The owner keys are written in the rebuild's transaction,
  so no process sees a rebuilt cache without an owner. A rebuild for the same
  host and user keeps `issue_triage` and `issue_triage_asked` in the same
  transaction: the viewer's own decisions, which no sync can read again.
  A row this build cannot read (a newer Git Console's kind of write) is left
  out, and the log says so. A Git Console from an older build drops both tables
  when it rebuilds a newer cache.
- **The viewer's decisions**. `issue_triage` and
  `issue_triage_asked` are local-only state in the cache, not a
  per-account state file, on purpose:
  - One claim across processes is one SQL statement (`triage::claim`: one
    `UPDATE` matched on `seq` and `decided_at_ms`), with SQLite's own
    lock. A state file is written whole; it would need a lock of its own
    that a crash must release, and the cache's lock besides.
  - The queue reads the decisions and the rows in one read, and the prune
    and `forget_unseen` keep a row that holds a decision. Across two files
    neither is one transaction (WAL commits per file).
  - A rebuild for the same host and user keeps both tables.
  No sync can read them again. The commits that stage, claim, take back or
  settle a decision (`Cache::durable`) therefore run with
  `synchronous=FULL`, and with `fullfsync` (macOS: without it `fsync` does
  not make the drive write), and go back to `NORMAL` after it in every
  path. A batch is one commit. `checkpoint_fullfsync` is on for every
  connection that can run a checkpoint: it moves those commits into the
  file and then restarts, truncates or deletes the WAL. A checkpoint of
  500 pages took 1.9 ms (p95 2.8 ms) without it and 6.9 ms (p95 8.7 ms)
  with it (median of 60, same disk). With `NORMAL` a power loss could drop the last commits: the write
  is on GitHub, and the `sending` claim that says so is gone. A claim took
  24 µs (p99 38 µs) with `NORMAL`, 49 µs (p99 75 µs) with `FULL` and
  2.8 ms (p99 6.4 ms) with both (median of 300, Apple SSD, macOS,
  2026-11-25; under load the p99 was 14 ms). It runs on the cache thread; a
  batch of 300 took 14 ms.
  A snooze is not durable: the user sees the row again. If the file itself
  is lost or damaged, the staged decisions with their typed comments, the
  snoozes, the asks and the signs that a write may have gone out are lost;
  GitHub has what was sent.
- A handle belongs to what it opened the cache for: host, user, token scopes,
  `cache_version` and `user_version`. Before each job each cache
  thread reads these again (one short read). When another process rebuilt the
  file since, the handle refuses that job and every later one with the error
  `cache` ("another Git Console rebuilt the cache…"), and changes nothing. Rows
  read with the old token never reach the new owner's cache. The TUI session
  then connects again and shows the new cache, opened as it is
  (`Rebuild::Refused`): when it does not fit this Git Console (other
  token scopes, another version), the session stops with a `cache` error and
  does not rebuild it back, or two Git Console windows would delete each
  other's rows in turn; `r` rebuilds it for this Git Console. A CLI command
  fails and is run again. A resync renews `cache_id` but is not a rebuild:
  other handles go on working. The check and the job's own transaction are two
  steps; a rebuild between them is not handled.
- `state.db` only migrates forward and keys on the stable text ID, never
  on the cache's integer `pk`.

## Tables

The DDL below is the design. The exact, tested DDL is `STEPS` in
`crates/core/src/cache/schema.rs`; it adds CHECK constraints (positive IDs
and numbers, `owner/name` shape, label JSON is an array, and review and CI
values only together with `detail_fetched_at_ms`). If the two differ, the
code wins and this file must be fixed in the same change.

```sql
CREATE TABLE meta (
  key   TEXT PRIMARY KEY,           -- host, user_db_id, login, scopes, cache_version, event_seq, events_gone_seq, cache_id, change_log_id, change_log_passed_ms, change_log_alerted_seq, change_events_gone_seq, last_prune_ms, last_event_prune_ms, optimized_at_ms, optimized_pages, optimized_rowid_<table>
  value TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE repos (
  repo_db_id    INTEGER PRIMARY KEY,  -- unique within one host; one host per file
  node_id       TEXT NOT NULL UNIQUE,
  full_name     TEXT NOT NULL,        -- mutable; each read of the default branch stores it
  is_private    INTEGER NOT NULL CHECK (is_private IN (0, 1)),
  fetched_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE repo_names (             -- resolves old owner/repo refs (ADR 0006): each
                                      -- name the host gave, or answered with the repo
  full_name     TEXT NOT NULL COLLATE NOCASE,
  repo_db_id    INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  first_seen_ms INTEGER NOT NULL,
  last_seen_ms  INTEGER NOT NULL,
  PRIMARY KEY (full_name, repo_db_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE pull_requests (
  pk               INTEGER PRIMARY KEY,   -- FTS rowid; local only, never exported
  repo_db_id       INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  number           INTEGER NOT NULL,
  node_id          TEXT NOT NULL UNIQUE,
  title            TEXT NOT NULL,
  body             TEXT NOT NULL DEFAULT '',  -- step 58: in pr_bodies
  author_login     TEXT,                  -- NULL: GitHub gave no account
  author_is_bot    INTEGER NOT NULL DEFAULT 0 CHECK (author_is_bot IN (0, 1)),  -- step 45: author_kind
  state            TEXT NOT NULL CHECK (state IN ('open', 'closed', 'merged')),
  is_draft         INTEGER NOT NULL CHECK (is_draft IN (0, 1)),
  labels_json      TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(labels_json)),
  review_decision  TEXT,                  -- NULL until the GraphQL batch
  ci_state         TEXT,
  head_sha         TEXT,
  comments_count   INTEGER NOT NULL DEFAULT 0,
  created_at_ms    INTEGER NOT NULL,
  updated_at_ms    INTEGER NOT NULL,
  host_updated_at  TEXT NOT NULL,         -- verbatim watermark (ADR 0004)
  fetched_at_ms    INTEGER NOT NULL,
  detail_fetched_at_ms INTEGER,
  last_opened_ms   INTEGER,
  UNIQUE (repo_db_id, number)
) STRICT;
CREATE INDEX pr_updated ON pull_requests (updated_at_ms);

CREATE TABLE section_members (         -- which PRs a saved section currently shows
  section_key   TEXT NOT NULL,         -- the normalized query itself
  pr_pk         INTEGER NOT NULL REFERENCES pull_requests (pk) ON DELETE CASCADE,
  first_seen_ms INTEGER NOT NULL,
  last_seen_ms  INTEGER NOT NULL,
  PRIMARY KEY (section_key, pr_pk)
) STRICT, WITHOUT ROWID;
CREATE INDEX section_members_pr ON section_members (pr_pk);

CREATE TABLE sync_state (              -- ADR 0007, 0015
  scope              TEXT PRIMARY KEY, -- 'section:<key>', 'ci', 'review', 'pr:<ref>'
  etag               TEXT,
  host_watermark     TEXT,
  cursor             TEXT,
  last_synced_at_ms  INTEGER,
  next_due_at_ms     INTEGER,
  next_allowed_at_ms INTEGER,
  lease_owner        TEXT,
  lease_until_ms     INTEGER,
  last_error         TEXT
) STRICT, WITHOUT ROWID;

-- Schema step 25: words, and text inside words. Step 58 reads
-- them from `pr_text`, not from `pull_requests`.
CREATE VIRTUAL TABLE pr_fts USING fts5 (
  title, body,
  content = 'pr_text', content_rowid = 'pk',
  tokenize = "unicode61 remove_diacritics 2",
  prefix = '2 3'
);
CREATE VIRTUAL TABLE pr_trigram USING fts5 (
  title, body,
  content = 'pr_text', content_rowid = 'pk',
  tokenize = "trigram remove_diacritics 1"
);

-- Schema step 42: `:xray pr`. CHECKs as in `schema.rs`.
ALTER TABLE review_threads ADD COLUMN commit_known INTEGER NOT NULL DEFAULT 0;
ALTER TABLE review_threads ADD COLUMN commit_oid TEXT;
CREATE TABLE pr_commit_lists (
  pr_pk         INTEGER PRIMARY KEY REFERENCES pull_requests (pk) ON DELETE CASCADE,
  head_oid      TEXT NOT NULL,
  listed        INTEGER NOT NULL,
  total         INTEGER NOT NULL,       -- total >= listed
  fetched_at_ms INTEGER NOT NULL
) STRICT;
CREATE TABLE pr_commit_list_commits (
  pr_pk INTEGER NOT NULL REFERENCES pr_commit_lists (pr_pk) ON DELETE CASCADE,
  position INTEGER NOT NULL, oid TEXT NOT NULL, headline TEXT NOT NULL,
  author_name TEXT, author_login TEXT, authored_at_ms INTEGER,
  committed_at_ms INTEGER NOT NULL, additions INTEGER NOT NULL,
  deletions INTEGER NOT NULL, changed_files INTEGER,  -- NULL: not counted
  PRIMARY KEY (pr_pk, position), UNIQUE (pr_pk, oid)
) STRICT, WITHOUT ROWID;
CREATE TABLE commit_file_lists (
  repo_db_id INTEGER NOT NULL REFERENCES repos (repo_db_id) ON DELETE CASCADE,
  oid TEXT NOT NULL, listed INTEGER NOT NULL, complete INTEGER NOT NULL,
  fetched_at_ms INTEGER NOT NULL,
  PRIMARY KEY (repo_db_id, oid)
) STRICT, WITHOUT ROWID;
CREATE TABLE commit_files (
  repo_db_id INTEGER NOT NULL, oid TEXT NOT NULL, position INTEGER NOT NULL,
  path TEXT NOT NULL, previous_path TEXT, status TEXT NOT NULL,
  additions INTEGER, deletions INTEGER,  -- NOT NULL until step 46; NULL: no count
  PRIMARY KEY (repo_db_id, oid, position),
  FOREIGN KEY (repo_db_id, oid) REFERENCES commit_file_lists (repo_db_id, oid) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

-- Schema step 43: PR versions. CHECKs as in `schema.rs`.
ALTER TABLE pr_commit_list_commits ADD COLUMN facts_known INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pr_commit_list_commits ADD COLUMN ci_state TEXT;     -- GitHub's rollup word
ALTER TABLE pr_commit_list_commits ADD COLUMN parent_count INTEGER;
ALTER TABLE pr_commit_list_commits ADD COLUMN first_parent TEXT;
CREATE TABLE pr_version_reads (
  pr_pk INTEGER PRIMARY KEY REFERENCES pr_commit_lists (pr_pk) ON DELETE CASCADE,
  base_oid TEXT NOT NULL, opened_at_ms INTEGER NOT NULL,
  events_listed INTEGER NOT NULL, events_total INTEGER NOT NULL,    -- total >= listed
  reviews_listed INTEGER NOT NULL, reviews_total INTEGER NOT NULL,  -- total >= listed
  fetched_at_ms INTEGER NOT NULL,
  refusals INTEGER NOT NULL DEFAULT 0, refused_since_ms INTEGER  -- NULL iff 0
) STRICT;
CREATE TABLE pr_timeline_events (
  pr_pk INTEGER NOT NULL REFERENCES pr_version_reads (pr_pk) ON DELETE CASCADE,
  event_id TEXT NOT NULL, position INTEGER NOT NULL,
  kind TEXT NOT NULL,  -- head_force_push, base_change, base_force_push
  occurred_at_ms INTEGER NOT NULL, actor_login TEXT,
  before_oid TEXT, before_headline TEXT, before_ci TEXT,  -- NULL oid: collected
  after_oid TEXT, after_ci TEXT,
  PRIMARY KEY (pr_pk, event_id), UNIQUE (pr_pk, position)
) STRICT, WITHOUT ROWID;
CREATE TABLE pr_version_reviews (
  pr_pk INTEGER NOT NULL REFERENCES pr_version_reads (pr_pk) ON DELETE CASCADE,
  review_id TEXT NOT NULL, position INTEGER NOT NULL, author_login TEXT,
  state TEXT NOT NULL,  -- APPROVED, CHANGES_REQUESTED, COMMENTED, DISMISSED
  submitted_at_ms INTEGER, commit_oid TEXT,  -- NULL commit: collected
  PRIMARY KEY (pr_pk, review_id), UNIQUE (pr_pk, position)
) STRICT, WITHOUT ROWID;

-- Schema step 44: two versions compared. CHECKs and the two
-- triggers as in `schema.rs`.
CREATE TABLE version_compares (
  pr_pk INTEGER NOT NULL REFERENCES pull_requests (pk) ON DELETE CASCADE,
  a_oid TEXT NOT NULL, b_oid TEXT NOT NULL,  -- the older head, the newer; a <> b
  base_oid TEXT NOT NULL,                    -- the PR's base at the read
  a_base TEXT, b_base TEXT,                  -- merge bases; NULL: not known
  how TEXT NOT NULL,  -- pushed, rewritten (one merge base), new_base (two), base_not_known
  complete INTEGER NOT NULL,                 -- 0: stopped at 300 paths
  fetched_at_ms INTEGER NOT NULL,
  PRIMARY KEY (pr_pk, a_oid, b_oid)
) STRICT, WITHOUT ROWID;
CREATE TABLE version_compare_files (
  pr_pk INTEGER NOT NULL, a_oid TEXT NOT NULL, b_oid TEXT NOT NULL,
  position INTEGER NOT NULL, path TEXT NOT NULL, previous_path TEXT,
  status TEXT NOT NULL, is_dir INTEGER NOT NULL,
  a_blob TEXT, b_blob TEXT,                  -- NULL: absent at that head, or not given
  additions INTEGER, deletions INTEGER,      -- both NULL: not counted
  no_count TEXT,                             -- binary, too_large, not_text, not_given;
                                             -- step 46: not_utf8
  from_base INTEGER,                         -- 1: only the new base; NULL: not known
  PRIMARY KEY (pr_pk, a_oid, b_oid, position),
  FOREIGN KEY (pr_pk, a_oid, b_oid) REFERENCES version_compares ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

-- Schema step 45: who wrote a PR, a review or a comment, as
-- GitHub types the account. `author_kind` replaces `author_is_bot`.
ALTER TABLE pull_requests ADD COLUMN author_kind TEXT;    -- 'user', 'bot'; NULL: not known
ALTER TABLE review_comments ADD COLUMN author_kind TEXT;  -- the same
ALTER TABLE pull_requests ADD COLUMN bot_approvals INTEGER;          -- of `approvals`
ALTER TABLE pull_requests ADD COLUMN bot_changes_requested INTEGER;  -- of `changes_requested`

-- Schema step 46: honest counts. Both tables are built again
-- (SQLite cannot change a column-level CHECK: 3.53's ADD and DROP
-- CONSTRAINT work only on named constraints); CHECKs and the two compare
-- triggers as in `schema.rs`.
-- commit_files: additions and deletions NULL (both or neither): GitHub
-- gave no count. Step 47: a rename or a copy may have none too.
-- version_compare_files: no_count may also be 'not_utf8'.

-- Schema step 47: the PR's own change after a new base. All
-- four or none; CHECKs and the two remade compare triggers as in
-- `schema.rs`. `version_compares.own_complete`: both own lists whole
-- (new_base only). `commit_files` is built again without the rule that
-- a rename or a copy always has a count; stored 0/0 renames and copies
-- (commit files, compared files of a push) become no count.
ALTER TABLE version_compares ADD COLUMN own_complete INTEGER;        -- 0, 1; NULL: not read
ALTER TABLE version_compare_files ADD COLUMN own_additions INTEGER;  -- newer head vs its merge base
ALTER TABLE version_compare_files ADD COLUMN own_deletions INTEGER;
ALTER TABLE version_compare_files ADD COLUMN was_additions INTEGER;  -- older head vs its merge base
ALTER TABLE version_compare_files ADD COLUMN was_deletions INTEGER;
-- Schema step 48: `:xray path`. CHECKs as in `schema.rs`.
CREATE TABLE merged_windows (            -- merge times stored whole, per repo
  repo_db_id INTEGER PRIMARY KEY REFERENCES repos ON DELETE CASCADE,
  branch TEXT NOT NULL,                  -- the default branch they are for
  from_ms INTEGER NOT NULL, to_ms INTEGER NOT NULL,  -- to_ms >= from_ms
  fetched_at_ms INTEGER NOT NULL);       -- the newest read that added to it
-- No table for a line's origin : the blame, the merge
-- base and a commit's PRs stay in memory for the run
-- (`xray::line::Keep`), and the PR's detail is stored as opening it
-- stores it. `Cache::stored_commit` reads the PRs whose merge commit a
-- commit is (`merged_prs.merge_oid`), and where it stands by the landed
-- row's placement (#662). `landed_commits.pr_number` is one choice the landed sync made
-- (a merged PR into the default branch, else the merge commit's): it is
-- never the list of the PRs that hold the commit.
CREATE TABLE merged_prs (                -- PRs merged into the default branch
  repo_db_id INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  number INTEGER NOT NULL, branch TEXT NOT NULL,
  title TEXT NOT NULL, author_login TEXT,
  author_kind TEXT,                      -- 'user', 'bot'; NULL: not known
  merged_at_ms INTEGER NOT NULL,
  merge_oid TEXT,                        -- NULL: GitHub names none
  listed INTEGER NOT NULL,               -- 0 to 100 files read
  total INTEGER NOT NULL,                -- GitHub's count; >= listed
  reviews_json TEXT NOT NULL,            -- each reviewer's last: login, kind, state, at_ms
  reviews_total INTEGER NOT NULL,        -- >= the reviews listed
  fetched_at_ms INTEGER NOT NULL,
  PRIMARY KEY (repo_db_id, number));
CREATE INDEX merged_prs_time ON merged_prs (repo_db_id, merged_at_ms);
CREATE TABLE merged_pr_files (repo_db_id INTEGER NOT NULL, number INTEGER NOT NULL,
  path TEXT NOT NULL, PRIMARY KEY (repo_db_id, number, path),
  FOREIGN KEY (repo_db_id, number) REFERENCES merged_prs ON DELETE CASCADE);
CREATE INDEX merged_pr_files_path ON merged_pr_files (repo_db_id, path);
CREATE TABLE path_facts (                -- one read of a repo's facts
  repo_db_id INTEGER PRIMARY KEY REFERENCES repos ON DELETE CASCADE,
  branch TEXT,                           -- NULL: no default branch (empty repo)
  owners TEXT NOT NULL,                  -- 'none', 'text', 'too_large', 'binary'
  owners_place TEXT,                     -- NULL only with 'none'
  owners_text TEXT,                      -- only with 'text': host text
  owner_errors TEXT,                     -- JSON lines GitHub reports; NULL: no list
  fetched_at_ms INTEGER NOT NULL);
CREATE TABLE path_kinds (repo_db_id INTEGER NOT NULL REFERENCES path_facts ON DELETE CASCADE,
  path TEXT NOT NULL, kind TEXT NOT NULL,  -- 'file', 'folder', 'missing', 'other'
  fetched_at_ms INTEGER NOT NULL, PRIMARY KEY (repo_db_id, path));
CREATE TABLE check_history (             -- finished check runs, 30 days (rule 50)
  repo_db_id INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  check_key TEXT NOT NULL,               -- 'run:<database ID>'
  name TEXT NOT NULL, workflow TEXT,     -- host text
  head_oid TEXT NOT NULL, conclusion TEXT NOT NULL,  -- verbatim
  started_at_ms INTEGER NOT NULL,
  completed_at_ms INTEGER NOT NULL,      -- never before started_at_ms
  PRIMARY KEY (repo_db_id, check_key));
CREATE INDEX check_history_end ON check_history (completed_at_ms);
ALTER TABLE check_history ADD COLUMN app_id INTEGER;  -- rule 85: the app's database ID; NULL: not known
ALTER TABLE pr_checks ADD COLUMN app_id INTEGER;      -- rule 85: a check run's app; NULL: not known
ALTER TABLE pr_checks ADD COLUMN is_required INTEGER; -- rule 86: GitHub's isRequired, 0 or 1; NULL: not asked
ALTER TABLE pull_requests ADD COLUMN asked_updated_ms INTEGER;  -- rule 51: the update read for
ALTER TABLE pull_requests ADD COLUMN asked_read_ms INTEGER;     -- when; NULL with the one above
ALTER TABLE pull_requests ADD COLUMN asked_at_ms INTEGER;       -- my request; NULL: not known
ALTER TABLE pr_detail_state ADD COLUMN life_json TEXT  -- rule 52; NULL: not read yet
  CHECK (life_json IS NULL OR (json_valid(life_json) AND json_type(life_json) = 'object'
    AND json_type(life_json, '$.reviews') = 'array' AND json_type(life_json, '$.total') = 'integer'
    AND json_extract(life_json, '$.total') >= json_array_length(life_json, '$.reviews')));
ALTER TABLE pr_detail_state ADD CONSTRAINT life_journey CHECK (...);  -- rule 71: `journey`
  --   absent (not read yet), or an object with `draft` (boolean), `items` and `approvals`
  --   (arrays), `total` and `approvals_total` (integers, at least their arrays' lengths)
  --   and `merged_by` (an object or null)
ALTER TABLE pr_detail_state ADD COLUMN ci_state TEXT;  -- rule 61: '' for none; NULL: not kept
CREATE TABLE review_since (              -- rule 53: what changed since my latest review
  pr_pk INTEGER PRIMARY KEY REFERENCES pull_requests ON DELETE CASCADE,
  updated_ms INTEGER NOT NULL, read_ms INTEGER NOT NULL,   -- the update read for; when
  head_oid TEXT NOT NULL, review_oid TEXT NOT NULL,        -- the pair read for
  review_at_ms INTEGER NOT NULL, review_state TEXT NOT NULL,  -- verbatim; DISMISSED once dismissed
  commits INTEGER,                        -- after the reviewed one; NULL: not among the last 100
  forced INTEGER NOT NULL, forced_more INTEGER NOT NULL,   -- force pushes after my review
  dismissed_from TEXT, dismissed_by_push INTEGER,          -- from the dismissal event; NULL: not read
  CHECK (review_state = 'DISMISSED' OR (dismissed_from IS NULL AND dismissed_by_push IS NULL)),
  CHECK (head_oid <> review_oid OR (commits IS 0 AND forced = 0))) STRICT;
ALTER TABLE sync_state ADD COLUMN since_error TEXT;  -- rule 53: why the last read failed
CREATE TABLE issue_links (               -- rule 54: the issues a :next row closes
  pr_pk INTEGER PRIMARY KEY REFERENCES pull_requests ON DELETE CASCADE,
  updated_ms INTEGER NOT NULL, read_ms INTEGER NOT NULL,   -- the update read for; when
  links_json TEXT NOT NULL CHECK (json_valid(links_json)   -- links::to_stored
    AND json_type(links_json, '$.issues') IS 'array'
    AND coalesce(json_type(links_json, '$.more') IN ('true', 'false'), 0))) STRICT;
ALTER TABLE sync_state ADD COLUMN links_error TEXT;  -- rule 54: why the last read failed
ALTER TABLE commit_file_lists ADD COLUMN patches INTEGER NOT NULL DEFAULT 0
  CHECK (patches IN (0, 1));                         -- rule 55: read with patches
ALTER TABLE commit_files ADD COLUMN patch TEXT;      -- rule 55: the file's patch in that commit
CREATE TRIGGER commit_files_patch_insert ...;        -- rule 55: no patch in a list without patches
ALTER TABLE landed_commits ADD COLUMN pr_size_at_ms INTEGER      -- rule 56: when the size was read
  CHECK (pr_size_at_ms IS NULL OR pr_state = 'pr');
ALTER TABLE landed_commits ADD COLUMN pr_additions INTEGER ...;  -- rule 56: the merged PR's size;
ALTER TABLE landed_commits ADD COLUMN pr_deletions INTEGER ...;  --   all three or none, none
ALTER TABLE landed_commits ADD COLUMN pr_changed_files INTEGER ...; -- before the read
CREATE TABLE event_pr_reads (            -- rule 57: the PR of a push, as the events sync read it
  event_key TEXT PRIMARY KEY REFERENCES events ON DELETE CASCADE,
  repo_db_id INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  read_at_ms INTEGER,                                -- the last read that ended well; NULL: none yet
  pr_number INTEGER,                                 -- NULL: no PR from the branch, or two
  head_oid TEXT,                                     -- the PR's head at the read (lower-case hex)
  additions INTEGER, deletions INTEGER, changed_files INTEGER, -- its size at that head;
                                                     --   all three or none
  due INTEGER NOT NULL DEFAULT 0,                    -- 1: no PR or failed, but a later read on its branch found one
  failures INTEGER NOT NULL DEFAULT 0,               -- strikes: reads that failed alone since the last good one
  failed_at_ms INTEGER,                              -- the last strike
  held_until_ms INTEGER,                             -- a hold for others' failure ends then; no strike
  CHECK (...)) STRICT;
CREATE INDEX event_pr_reads_by_pr ON event_pr_reads (repo_db_id, pr_number, read_at_ms);
CREATE TRIGGER event_pr_reads_repo ...;              -- rule 57: the read's repo is its event's
CREATE TABLE pr_bodies (                 -- rule 58: a PR's body; no row: the body is empty
  pr_pk INTEGER PRIMARY KEY REFERENCES pull_requests ON DELETE CASCADE,
  body  TEXT NOT NULL CHECK (body <> '')) STRICT;
ALTER TABLE pull_requests DROP COLUMN body;          -- rule 58: moved to pr_bodies
CREATE TRIGGER pr_body_stays ...;                    -- rule 58: a body never moves to another PR
CREATE VIEW pr_text (pk, title, body) AS             -- rule 58: what the search indexes hold
  SELECT p.pk, p.title, coalesce(b.body, '') FROM pull_requests p
  LEFT JOIN pr_bodies b ON b.pr_pk = p.pk;
CREATE TRIGGER pr_ai ...; CREATE TRIGGER pr_bd ...; CREATE TRIGGER pr_au ...;  -- rule 58: keep
CREATE TRIGGER pr_body_ai ...; CREATE TRIGGER pr_body_au ...;                  --   both search
CREATE TRIGGER pr_body_ad ...;                                                 --   indexes
CREATE TABLE config_repos_not_found (    -- rule 62: [changes] repos GitHub did not find
  full_name     TEXT PRIMARY KEY COLLATE NOCASE   -- as the config spells it
                CHECK (full_name LIKE '%_/_%'),
  checked_at_ms INTEGER NOT NULL                   -- when the lookup started
) STRICT, WITHOUT ROWID;
ALTER TABLE landed_commits ADD COLUMN rollup_read_ms INTEGER;  -- rule 65: NULL: never read
ALTER TABLE landed_commits ADD COLUMN rollup_state TEXT         -- rule 65: GitHub's word; NULL
  CHECK (rollup_state IS NULL                                    --   with a read: no checks
         OR (rollup_state <> '' AND rollup_read_ms IS NOT NULL));
ALTER TABLE landed_commits ADD COLUMN rollup_failed TEXT        -- rule 65: [{name, failed}] for
  CHECK (rollup_failed IS NULL OR (rollup_state IN ('FAILURE', 'ERROR')  -- that failing state;
         AND json_valid(rollup_failed) AND json_type(rollup_failed) = 'array'));  -- NULL: not read
ALTER TABLE landed_commits ADD COLUMN rollup_failed_push TEXT   -- rule 66: [{name, failed}] of
  CHECK (rollup_failed_push IS NULL                             --   push and merge-queue
         OR (rollup_state IN ('FAILURE', 'ERROR')               --   workflows; NULL: not read
             AND json_valid(rollup_failed_push) AND json_type(rollup_failed_push) = 'array'));
ALTER TABLE landed_commits ADD COLUMN rollup_missing_ms INTEGER -- rule 66: GitHub has no such
  CHECK (rollup_missing_ms IS NULL OR rollup_read_ms IS NULL);  --   commit, said at this time
ALTER TABLE landed_commits ADD COLUMN rollup_passed TEXT        -- rule 104: [{name, checks}]
  CHECK (rollup_passed IS NULL OR (rollup_read_ms IS NOT NULL   --   that passed;
         AND json_valid(rollup_passed) AND json_type(rollup_passed) = 'array'));  -- NULL: not read
ALTER TABLE landed_commits ADD COLUMN mapped_seq INTEGER       -- rule 69: when gic mapped it,
  CHECK (mapped_seq IS NULL OR mapped_seq > 0);                 --   from meta `landed_seq`
CREATE UNIQUE INDEX landed_mapped_seq ON landed_commits (mapped_seq);
CREATE TRIGGER landed_mapped_seq_required ...;  -- rule 69: an insert needs it
CREATE TRIGGER landed_mapped_seq_stays ...;     -- rule 69: it never changes
ALTER TABLE pr_detail_state ADD COLUMN base_oid TEXT           -- rule 70: `baseRefOid`;
  CHECK (base_oid IS NULL OR (length(base_oid) IN (40, 64)      --   NULL: not read
         AND base_oid NOT GLOB '*[^0-9a-f]*'));
-- Schema step 72: base drift, rule 72. CHECKs as in `schema.rs`:
-- the facts are all there or none, and a failure has its time.
CREATE TABLE pr_base_drift (
  pr_pk INTEGER PRIMARY KEY REFERENCES pull_requests (pk) ON DELETE CASCADE,
  head_oid TEXT, base_ref TEXT,          -- the head and base the read was for
  default_branch TEXT,                   -- the repo's, as the read found it
  tip_oid TEXT, tip_at_ms INTEGER,       -- the base branch's tip then; its commit time
  merge_base_oid TEXT, merge_base_at_ms INTEGER,
  host_commits INTEGER,                  -- GitHub's `behind_by`: merged branches too
  fetched_at_ms INTEGER,                 -- when the last good read started
  error TEXT, error_at_ms INTEGER);      -- the last failed read: its code and start
-- Schema step 73: which read a failure belongs to, rule 72.
ALTER TABLE pr_base_drift ADD COLUMN error_head_oid TEXT;  -- the head and base the
ALTER TABLE pr_base_drift ADD COLUMN error_base_ref TEXT;  --   failed compare was for
ALTER TABLE pr_base_drift ADD COLUMN prs_error TEXT;       -- a failed read of the merged
ALTER TABLE pr_base_drift ADD COLUMN prs_error_at_ms INTEGER;  -- PRs after good facts
-- Schema step 76: a base change's branch names, rule 76.
ALTER TABLE pr_timeline_events ADD COLUMN from_ref TEXT  -- `previousRefName` or `oldBase`,
  CHECK (from_ref IS NULL OR (kind = 'base_change' AND from_ref <> ''));  -- host text;
ALTER TABLE pr_timeline_events ADD COLUMN to_ref TEXT    -- `currentRefName` or `newBase`;
  CHECK (to_ref IS NULL OR (kind = 'base_change' AND to_ref <> ''));      -- NULL: not known
ALTER TABLE pr_timeline_events ADD COLUMN automatic INTEGER NOT NULL DEFAULT 0  -- 1: GitHub
  CHECK (automatic = 0 OR (automatic = 1 AND kind = 'base_change'));          --   made it
-- Schema step 82: the commits that left a PR at a base change,
-- rule 82. Oid CHECKs as in `schema.rs`; triggers refuse every UPDATE.
ALTER TABLE pr_version_reads ADD COLUMN base_ref TEXT  -- `baseRefName`, host text;
  CHECK (base_ref IS NULL OR base_ref <> '');          --   NULL: not known
CREATE TABLE pr_base_change_reads (     -- two whole reads saw the base change
  pr_pk INTEGER NOT NULL REFERENCES pull_requests (pk) ON DELETE CASCADE,
  event_id TEXT NOT NULL,               -- GitHub's node ID of the base change
  head_oid TEXT NOT NULL,               -- the one head of both reads
  from_base_oid TEXT NOT NULL, to_base_oid TEXT NOT NULL,  -- different (CHECK)
  fetched_at_ms INTEGER NOT NULL CHECK (fetched_at_ms > 0),  -- the read after
  PRIMARY KEY (pr_pk, event_id));
CREATE TABLE pr_base_change_left (      -- none: no commit left
  pr_pk INTEGER NOT NULL, event_id TEXT NOT NULL,
  position INTEGER NOT NULL,            -- in the list before
  oid TEXT NOT NULL,
  PRIMARY KEY (pr_pk, event_id, position), UNIQUE (pr_pk, event_id, oid),
  FOREIGN KEY (pr_pk, event_id) REFERENCES pr_base_change_reads ON DELETE CASCADE);
```

Search (`Cache::search`, `crate::search`):
- `pr_fts` splits words on `-` and `_`, so `token` finds `refresh_token`
  and `list` finds `pr-list`. Each typed term is a prefix (`codespace`
  finds `codespaces`). `pr_trigram` finds a term inside a word (`token` in
  `accessToken`). A term under 3 characters uses `pr_fts` only.
- A PR matches when it holds every term, in either index. PRs that hold
  every term as a word come first, by bm25 with the title weighted 10 to
  1; then the rest, newest update first.
- Every term is quoted, so FTS5 syntax typed by a user is text.
- The snippet comes from the row, not from FTS5 `snippet()`: that read each
  body again and took 30 to 70 ms for 200 rows.
- The indexes' shadow tables carry no planner statistics
  (`forget_index_statistics`), and the connection opens again after each
  `PRAGMA optimize` (only when due, see Connection). Statistics taken
  while an index was nearly empty made every write of a new cache's first
  session 5 times slower, growing with the index: a sync that changed 50 PRs in a 10,000-PR cache took 2.3 s.
- Numbers (release, 10,000 PRs of 4 KB, `searching_ten_thousand_prs_is_fast`):
  a search 3 to 30 ms; a sync that changes 50 PRs 90 ms; both indexes add
  about 110 MB to 33 MB of rows. A write in which FTS5 merges segments
  takes 2 to 4 times as long; after one write of 10,000 PRs, the 4th to
  6th sync pay those merges.

Schema step 26 adds the same two indexes over review comment bodies
(`comment_fts`, `comment_trigram`, keyed by `comment_db_id`) and over
landed commit headlines (`landed_fts`, `landed_trigram`). A PR matches a
term in its title, body or any of its comments; a landed commit in its
headline. `landed_commits` has no integer key: its indexes use its
implicit rowid, which upserts keep but a VACUUM can renumber. After a
VACUUM, `rebuild` both landed indexes. The events prune removes landed
commits with their events: it rewrites both landed indexes and empties
the WAL, so a pruned headline leaves the file.

Schema step 27 stores each PR's own commits (`pr_commits`: the first 100
of the detail fetch, keyed by `commit_pk`, one row per PR and oid) with
the same two indexes over their messages. A commit's message never
changes: a complete detail list deletes the commits no longer in the PR
and adds the new ones, so the indexes change only for what changed. A
partial list adds messages but keeps cached commits that it did not return.
An answer that did not ask for commits keeps the stored ones.

Schema step 28 adds, for `pr threads`, each comment's
`author_association` and `state` (`SUBMITTED`, or `PENDING` for the
viewer's own unsent review), verbatim, and each thread's
`viewer_can_resolve` (0 or 1). Rows stored before are NULL: not known,
and the records say `"unknown"`. The next detail fetch fills them.

Schema step 42 adds, for `:xray pr`, each thread's commit
(`commit_known`, `commit_oid`), a PR's commit list (`pr_commit_lists`,
`pr_commit_list_commits`) and commits' files (`commit_file_lists`,
`commit_files`); rule 42 says how they are written and read.

Schema step 43 adds, for PR versions, each listed commit's
CI rollup and parents (`facts_known` 0 on rows stored before) and, per
stored commit list, what its first page told about versions
(`pr_version_reads`, `pr_timeline_events`, `pr_version_reviews`); rule
43 says how they are written and read.

Schema step 44 adds compares of two versions of a PR
(`version_compares`, `version_compare_files`); rule 44 says how they are
written and read.

Schema step 45 keeps who wrote each PR, review and comment as
GitHub types the account (`author_kind` in place of `author_is_bot`,
and `kind` in place of `bot` in stored reviews and comments), and the
approvals and change requests by bots (`bot_approvals`,
`bot_changes_requested`); rule 45 says how they are written and read.

Schema step 46 lets a commit's file have no line counts
(`commit_files.additions` and `deletions` NULL) and a compared file be
`not_utf8`; rule 46 says how they are written and read.

Schema step 47 stores, after a new base, the size of the PR's
own change to each file it changed at each version (`own_additions`,
`own_deletions`, `was_additions`, `was_deletions`); rule 47 says how
they are written and read.

Schema step 48 adds, for `:xray path`, the PRs merged into
each viewed repo's default branch with their first 100 files and
reviews (`merged_prs`, `merged_pr_files`), the merge times stored whole
(`merged_windows`), and the repo's facts and each path's kind
(`path_facts`, `path_kinds`); rule 48 says how they are written and
read.

Schema step 72 adds a PR's base drift (`pr_base_drift`):
the last good read of its base branch's tip and its merge base with the
PR's head, and the last failed read; rule 72 says how it is written and
read. Schema step 73 keeps the head and base a failed compare
was for, and a failed read of the merged PRs apart from it.

Schema step 74 (ADR 0034) adds issues: `issues` (one row per
issue, keyed like `pull_requests`), `issue_bodies` with the
`issue_text` view and the two search indexes `issue_fts` and
`issue_trigram`, `issue_fixes` (the PRs GitHub links as closing an
issue), `issue_details` and `issue_comments` (the last detail read, with
`issue_comment_fts` and `issue_comment_trigram`), `issue_members` (tab
membership, the twin of `section_members`) and `issue_triage` (the
viewer's own snoozes and staged decisions). Rule 74 says how they are
written and read.

Schema step 76 keeps the branch names of a base
change in the PR's timeline, and whether GitHub made it itself
(`from_ref`, `to_ref`, `automatic` on `pr_timeline_events`); rule 76
says how they are written and read.

Schema step 41 adds each thread's `viewer_can_unresolve` (0
or 1). GitHub gives one permission for each direction: a resolved
thread has `viewer_can_resolve` 0 and `viewer_can_unresolve` 1. Rows
stored before are NULL: not known. A resolve or an unresolve is refused
only when the stored field of its own direction is 0.

## Rules

1. One section fetch is one transaction (`Cache::record_section_fetch`). A
   failed or rejected record rolls back the whole fetch, including member
   removal and the sync time.
2. Every row a fetch writes carries the fetch's start time (`time::now_ms`
   once, before the first request), never the write time.
3. PR fields: an older `updatedAt` never overwrites newer fields; on a tie the
   later-started fetch wins. Review and CI details are ordered by fetch start
   alone, because finished CI does not change `updatedAt`. A record without
   details keeps the old details and their time. Never-fetched details read as
   unknown. CI of a commit other than the head is unknown. A review decision or
   CI state the answer did not say (a value Git Console does not know, or CI
   not for the head) is stored as unknown (`review_known` = 0, schema step 17; `ci_known` = 0, step 16), never as "none".
4. Write rows only with `INSERT … ON CONFLICT DO UPDATE`. Never `INSERT OR REPLACE`:
   external-content FTS does not support REPLACE.
   A stored search page and its final result can have equal values and
   read times. Skip updates whose assigned values already match, with
   null-safe comparisons. Compare effective retained facts too, such as
   known CI when a later answer has none. Equal timestamps alone never
   skip changed facts. A new read time still advances freshness, and
   only final successful completion changes sync state and prunes members.
5. A PR leaves a section by losing its `section_members` row. The PR row
   stays. Until it is merged and while no section holds it, its state is
   read alone (rule 88): a PR that merges leaves its sections, and the row
   must not say "open" until someone opens it.
6. Prune a section's members only after a complete fetch, by set difference:
   members this fetch did not see. Never by comparing clocks.
   A terminal search cursor alone is insufficient: visible PRs plus
   distinct null rows named by explicit access-error paths must match
   the host's count. A short result or an unknown access-error path
   stays incomplete, with `read_all` false.
   A fetch that started before the section's last successful fetch changes
   no membership and no freshness. One exception keeps busy sections true: after an incomplete fetch of a section whose query says
   `is:open` or `state:open`, the members it did not see are read by node
   ID (at most 200, 1 point per 100). A closed, merged or gone PR cannot be
   in the section, so it leaves at once, unless a fetch saw it since or a
   newer fetch of the section succeeded. A PR still open stays until a
   complete fetch, shown as not seen. The states it read are
   stored with it, in one transaction (rule 88). A failed read changes
   nothing. After a fetch that read every page but was incomplete only
   because organizations hid PRs (item 24), the unseen members are read
   in any section, and every one the host answers for leaves: the token
   can read it, so the walk would have listed it. A hidden PR gets no
   answer and stays, shown as not seen. GitHub answers a hidden
   node with `null` and a FORBIDDEN error (`saml_failure`), also inside
   other queries (cli/cli#5587, cli/cli#7881). While hidden members stay,
   each sync reads them again: 1 point per 100.
   A section's sync in the TUI stores each search page as it comes, in its
   own transaction: the PRs and their membership, no sync time, no prune
   (`record_section_page`, in every sync). Each row is an upsert with the walk's start time, so a newer
   stored row stays (rules 2 and 3). A page of a walk that started before the
   section's last stored sync changes nothing: that sync pruned what left.
   Before the first good sync the list shows the rows with no count. A
   sync that shows no pages (the CLI, MCP, `:next`'s searches) stores its
   whole list the same way once it has it: pages of 25 with 5 ms
   between them, then the transaction that prunes and sets the sync facts.
   In one transaction, 900 changed PRs held the write lock for 4 to 8 s at
   load 18 to 36; a page holds it for 0.1 s, at most 0.75 s.
   A walk that
   fails keeps the pages it stored, prunes nothing and leaves the sync
   facts as they were (time, completeness, total); only the error is
   stored, as for any failure. A walk that stops (a failure, Ctrl-C in
   the CLI, a failed last transaction) can leave rows the stored sync did
   not see: a member whose `first_seen_ms` is after `last_synced_at_ms`.
   The reader then calls the list not complete and not read whole, with
   the stored sync's time and total, so it never shows "2 of 2" beside
   252 rows. An issue tab's pages read the
   same way, through `issue_members`. While the walk runs, the due heads of its
   pages are read, 10 per query and only whole queries, so a sync sends
   no query more. The rest are read after the sync is stored.
   No head is read twice in a sync. Each answer shows at once; until
   then the head's CI is "not checked" (rule 26). The first page holds 10 PRs,
   so the first rows come after about 2 s, not after the whole walk (58
   PRs on cli/cli, after `r`: median 2.2 s against 9.0 s, 5 runs each),
   and a sync can take one page (1 point) more.
   The pages go before other background requests that wait (ADR 0008).
   The whole result is then stored as for any sync. `gic sync` stores only
   the whole result.
7. Retention, once a day across processes (`meta.last_prune_ms`), after a
   successful section sync: first forget sections that are not in
   the config (removed, or their query changed, since the key is the
   query): their `section_members` and `section:` rows of `sync_state` go. Issue tabs that are not in the config (nor `:next`'s two
   searches) are forgotten the same way (`Cache::keep_issue_tabs`, set
   when a command or the TUI has connected; `forget_tabs`); never
   with no tab known, and a config that does not load stops Git Console before.
   Triage repos are the triage sync's to forget (`triage::forget`), after
   every batch of repo facts was read whole. A repo the read says is lost
   (gone for the token, no triage permission, archived, issues off), and
   one the tab looks at no more (not in my world or the config, or
   skipped; not while a config repo was not found), gets a mark in `meta`
   (`triage_lost:<repo_db_id>`: since when). A sync that finds it triaged
   removes the mark; a repo with no members and no sync gets none. Another
   mark (`triage_gone:<repo_db_id>`: since when) names the repos that the
   last whole sync did not find, for `issue triage --repo`. A lost repo's
   members and `sync_state` row go when the mark
   and its last good read are both older than 30 days (one wrong moment lost rows that a cut read never gives back). Its
   `triage_repos` row goes at once only when it is gone, and with the
   members, or by its own age, when it is not looked at; a lost repo keeps
   it. A failed read,
   a denial, a permission GitHub did not give and an empty list mark
   nothing. Triage members that no read returned and no state read found
   open in the 30 days before their repo's last good read leave too,
   unless they hold a decision (`triage::forget_unseen`), but only after a
   sync whose state read was whole.
   Then delete PRs that are in no section and
   were neither fetched nor opened in the last 30 days, except those the
   change log holds as followed (rule 100: a change the last pass found,
   and the PRs its events are about), and `world` rows
   older than 14 days. Then delete blobs no stored diff names,
   commits' files that no stored commit list of their repo names,
   events older than 90 days, and repos that no PR, event or `world` row
   references. A world sync also removes the old events, once a day
   (`meta.last_event_prune_ms`): `gic activity --sync` syncs no
   section. An event so goes up to a day late. A prune that
   deleted PRs, events or commit files empties the WAL, so their text leaves the
   file. A failed prune keeps every row and does not fail the sync.
8. A PR shown outside any section shows its fetch age and refreshes on open.
9. The stable ID `pr:gh:<repo_db_id>:<number>` and the `ref` are built in `proto`
   from these columns. `pk` never leaves the database.

10. Every attempt is recorded in `sync_state` (`section:<key>`): the start of
    the last attempt and of the last success, completeness, the host's total,
    and the last error. A failure keeps the last good data and its time; a
    failure older than the last success is ignored. Reads return a section's
    PRs together with this status (`Cache::section`), in one read
    transaction: another process's sync never shows half.
    `last_synced_end_ms` (schema step 21) is when the last
    success ended, by the session's clock. The list is STALE when two
    polls were missed since then, or the last attempt failed. It counts
    from the end because a big section's sync takes about 90 s; the age it
    shows is the start, when the host was asked.
11. The PR row's key is `(repo_db_id, number)`; `node_id` is data.
12. The sync schedule is shared through `sync_state` (ADR 0015).
    `next_due_at_ms`: the slot is claimed until then; a process claims it
    only if the old value is in the past, in one statement (`claim_sync`).
    While its sync runs, the holder moves its own claim on 20 s before it
    runs out (`move_sync_claim`, `move_events_claim`: compare-and-set on
    the value it wrote), so a walk longer than its claim (27 to 30 s for a
    section) is not started again by another process. When the sync ends,
    a renewed claim goes back to its first end, so the next sync is due as
    before.
    `next_allowed_at_ms`: no try before then (backoff or the host's rate
    limit); set with a failure, cleared by the next success. A rate limit
    on any fetch holds every section (`hold_sections`), the
    section's own search too. `gic sync` sends nothing for a
    section a rate limit holds (`session::rate_hold`); a backoff after
    another failure does not hold that command. The world sync (scope
    `events`) and a resync store their rate limit there too, and on every
    section row (`hold_events`). They send nothing while that
    wait or a section's rate limit holds: the landed step reads the
    GraphQL bucket of the section search (`world_hold`). The open PR's
    reads (its detail, file list, diff, Viewed marks and commits) and a
    PR read by number send nothing while it holds, too: the stored data
    stays, and the view says why. So do a commit's files and
    diff, a compare of two versions with its counts and whole diff, the
    change since a head, `:xray path`, lines around a hunk, colours, job
    logs and a run's jobs, and in the shell and MCP the `--sync` of `pr
    status`, `xray`, `ci failures` and `agent-context`. The detail read starts when
    the hold ends. A row holding
    only a claim reads as "never attempted". A schedule that cannot be
    read is not taken as "no claim, no wait": the session logs it and
    tries again after a pause. `lease_owner` and
    `lease_until_ms` are unused. Schedule reads also apply `world_hold`
    to sections with no row, so a new or never-visited section cannot
    bypass another process's rate limit. The section and account wait
    come from one read transaction. The later wait wins. A network
    backoff on another section stays local. No sync attempt or success
    is added for the new section.

13. A PR's detail (ADR 0017, schema step 3) is a snapshot: `pr_detail_state`
    (fetch start, the host's totals, reviews and requested reviewers as JSON,
    and `head_oid`, the head its checks belong to: the PR view marks checks
    of an older head, schema step 10),
    `pr_checks` (key `run:<id>` or `status:<node id>`; status and conclusion
    verbatim), `review_threads` (key: node ID) and `review_comments` (key:
    database ID; read from GitHub's `fullDatabaseId` now, the same
    number its deprecated `databaseId` gave, so no stored key changed and
    there is no schema step). One fetch replaces them in one transaction; a fetch that
    started earlier than the stored one never replaces it. Threads and
    comments are kept by their keys: a row is written only when a
    stored column differs (`THREAD_COLUMNS`, `COMMENT_COLUMNS`, each
    checked against the table), so the comment search indexes change only
    for a changed body; rows the fetch did not return are removed. So are
    checks, by `check_key` (`CHECK_COLUMNS`): a refresh of an open
    PR with 100 unchanged checks writes none of them. No row means
    "never fetched", shown as unknown. A list fetch that did not ask for the
    viewer's review or the base branch keeps the stored values: not asked is
    not "none".
    Rules ALTER TABLE cannot add are triggers (schema step 10): `head_sha` is
    an object ID, and `sync_state.last_synced_at_ms` is never after
    `last_attempt_at_ms`.
    The snapshot also keeps the host's `updatedAt` of the PR it saw
    (`pr_updated_at_ms`, schema step 24). Prefetch reads a PR again
    when its list row is newer, or the column is NULL (stored before):
    both times are the host's, so a wrong local clock cannot loop it. It
    also reads it again for another head or CI state than the row shows
    (rule 61). A PR wanted by repo and number (landed and activity) is found by name as `find` finds it; with no row it is
    read by number, which stores its row and its snapshot at once.
    The snapshot also holds the host's merge commit (`merge_oid`, schema
    step 12). `merge_known = 0` marks snapshots from before that
    step: not asked, which is not "no merge commit". The PR view of a
    merged PR finds its landed commits by its number or by that commit
    (a rebase merge lands several), each with its CI and first release.

14. The viewer's latest submitted review (schema step 4) is part of
    the details: `my_review_known`, `my_review_oid`, `my_review_at_ms`, written
    with the other details. `my_review_known = 0` (rows from before step 4)
    reads as unknown, never as "not reviewed"; a review needs its commit and
    time. The list's `[re-review]` mark shows only when the head is known and
    differs from the reviewed commit, and never on the viewer's own PRs.
15. `review_changes` holds what changed between the reviewed commit and the
    head: new commits (JSON; NULL when the reviewed commit is not in the PR),
    force pushes after the review, and the paths that differ (JSON). One row
    per PR, for one pair of commits. The pair decides the content, so it is
    fetched once per pair; a read shows it only if the pair equals the PR
    row's review commit and head now. Each path carries `in_pr`:
    whether the PR's own diff has it. `false` means the base branch brought
    the change in, or the PR reverted it. It is unknown when the PR has
    more than 100 files, for a removal when the PR has renames (the host
    gives no old path), and on rows from an older build.

16. A PR's diff (schema step 5) is `pr_diffs` (head and base
    commits, the host's file count, fetch start) and `pr_diff_files` (in
    GitHub's order; `patch` NULL when GitHub sent none). One fetch replaces
    the set in one transaction; an older fetch changes nothing, unless the
    clock stepped back (`time::CLOCK_STEP_MS`, as for PRs). A
    fetched diff is sent as current only if the cache kept it. It is
    fetched again when the PR's head or base branch differs from the
    stored one (`base_ref`, schema step 7: a retargeted PR has a new diff
    on the same head). Each file keeps its blob at the head (`blob_oid`,
    schema step 13; none for a removed file). A diff stored before
    that step has `blob_oids_known = 0` and is fetched again once. The
    open PR's diff is fetched ahead after its detail read, or on open
    when the stored detail is fresh, the same way; a failed
    fetch ahead writes nothing.

17. Events (schema step 6) come from each world repo's activity
    feed: `events` (key `activity:<host id>`; kind, ref and times verbatim;
    stored once, never changed) and `event_sync` (the first page's ETag,
    the newest event of the last whole sync, and `complete_since_ms`: from
    then on the store holds every event). One repo's sync is one transaction.
    The daily prune removes events older than 90 days (founder) and moves an
    older `complete_since_ms` up to that limit: the store no longer
    holds what it removed. A sync did that in older builds: in a cache 90 days
    old each sync removed an event and wrote the landed search indexes again
    (12 to 20 MB). A sync reads 10
    minutes past the newest event of the last whole sync, because the host
    can list an event late; stored events are skipped. A newer
    event that a sync stored before it failed or stopped (its first page
    is stored at once) is no known part: the next sync reads past it. If it stops at 10 pages
    first, the store is complete only from the oldest event it read;
    later syncs read the older pages (rule 36). A repo's first sync stores
    its first page as it comes, in a transaction of its own: the events
    only, no sync state (`record_events_early`). The feeds show
    them after one request; the whole read is stored after it, as above.
    A walk that fails after it keeps those events, and the next sync is
    a first sync again. A failure keeps
    everything. A sync or failure is stored by its start, like a section
    (two processes share the cache, and a manual sync can take the
    claim and finish first): a sync that started before the stored
    success adds its unseen events but leaves the ETag, newest event,
    history and cursor of the newer read; one that started before a newer
    failed attempt stores its data but keeps that error; a failure older
    than the stored success or attempt changes nothing. The clock-step
    rule below applies. The landed sync (rule 19) follows the same
    order by start, except that one that started before the
    stored success stores nothing at all: its ETags, chain and frontier go
    on from a state that is no longer there, and the events it mapped stay
    due. A sync that stops at the stored history leaves
    `complete_since_ms` as it stands then: a read of older events may
    have moved it meanwhile. "My world" is the repos of the PRs in my
    sections, the repos in `world` (schema step 7: in the world within the
    last 14 days, so a PR that leaves a section does not drop its repo at
    once), and `[changes] repos`. Each world sync renews the `world` time
    only of the section repos and the `[changes] repos`. A repo that is in
    the world only through its `world` row does not renew it, so it leaves
    14 days after its last PR left my sections. The prune keeps
    repos that still have events or a `world` row. A `[changes] repos`
    entry that a lookup finds is stored with its `world` row in one
    transaction: the daily prune can run between two writes,
    and a repo row alone goes. A world sync that stops says so on the
    feeds until a repo's events are read after it (its `last_success_ms`
    is later), by this or another process. The activity feed's
    rows, total, new count and heatmap cover the repos in my world now
    (founder 2026-11-01): a repo that left it keeps its stored
    events for the retention, but they do not show, since its sync state
    no longer says how far they can be trusted. They show again when the
    repo is back. An agent's page (`gic activity`, MCP) covers the same
    repos.

18. "New since I last looked" (`:activity`) is by insertion order, not by
    event time: an event the host lists late is still new. Each event gets
    `seq` from the `meta` counter `event_seq`, which only grows (schema
    step 9); never use `rowid` as a cursor, as SQLite can reuse it
    after a delete. Landed has the same "since I last looked" by when a
    commit was mapped (rule 69). The look is kept per repo: the cache's
    random `cache_id` (`meta`), and for each repo ID a mark, the highest
    `seq` seen there and when. It is saved in the state directory
    (`looked/`, JSON) when the user leaves a feed that a successful read
    showed. A repo with no mark has no new events. A file from an older build held one look for every repo (`<at_ms> <cursor>
    <cache_id>`): it stays as `base`, the mark of each repo with none of
    its own, so no mark is lost or made up. A look from another cache ID
    (a rebuilt cache) reads as never looked, and the view says so. A
    refresh keeps the looks the view opened with.

19. What landed (schema step 8). Each landing event on the default
    branch (push, merge, merge-queue merge, force push; last 30 days) is
    mapped once to the commits it put there: the first-parent chain from
    its `after` back to its `before`. A force push lands only its `after`.
    `landed_events` records each mapped event as `done`, `gone` (its
    commit left the branch) or `unreached` (not reached yet: deeper than
    the history read so far; rule 39). `landed_commits` holds one row per commit (the newest event
    wins) with its PR: `pr` with a number, `none` (a direct push) or
    `unknown`. The PR is the merged PR into the branch, else the merged
    PR whose merge commit is the commit: a stacked PR merges with the
    layer below as its base, and its merge commit lands on the branch
    (ratatui#2872); else a PR that the push itself landed (rule 121). `workflow_runs` holds the Actions runs of `push` (default
    branch only) and `merge_group` (its queue branches), upserted by run
    ID. An upsert writes only a run whose state, attempt, name or times
    changed: the full re-read every 15 minutes rewrote
    every run, so `fetched_at_ms` is the time of the last change, or the
    first read. `landed_sync` keeps each list's ETag and the time from which it
    holds every run; a commit that landed before that and has no stored
    run has unknown CI, never "no runs". Runs older than 31 days go. One
    repo's sync is one transaction; a failure keeps everything.

20. The first release that holds a landed commit (schema step 11). A release is a published GitHub Release (pre-releases
    marked, drafts ignored); a repo without one uses its tags. The list is
    read after each sync that lands commits, and every 15 minutes while
    commits landed in the last 30 days. The read goes on past those 30
    days until the list holds 6 batches of releases that can start a
    release line, at most 4 pages (rule 109): the release rhythm
    needs them. Releases
    published before the 30 days hold no commit that landed in them: such
    a release keeps the place it has, and costs no compare for one (rule
    114). `release_tags` holds the last list as a whole,
    with the time each was published, from which time the list is
    complete (`landed_sync.tags_complete_from_ms`), and where it came from
    (`releases`, `tags`, or `none`: the repo has neither). A prerelease
    (rule 103) is flagged by GitHub or named so, and never the
    release GitHub marks Latest (`release_tags.latest`); the first release
    of each kind is placed by the same rules (`LandedRow::stable`).
    `main_chain` numbers the default branch's first-parent chain, older is
    lower, from the tip down to the oldest commit landed in reach (or the
    landed frontier, rule 39, if that is lower). Each
    sync that reads history numbers the new commits above the commit
    where the read meets the stored chain. A force push drops the rows
    above that commit; a read that meets nothing starts the chain again.
    Each tag's `base_seq` is the number of the newest chain commit it
    holds: its own commit's when that is on the chain, else its merge base
    with the branch (a REST compare `tip...tag`, read from page 2, which
    lists no files) when that is on the chain. A merge base off the chain
    (a release cut on its own line and merged back, as in one private repo;
    founder report 2026-11-06) is placed from the tag's own newest 100
    ancestors: the newest chain commit among them, kept only when a
    compare shows the tag does not hold the next chain commit up (the
    chain is a line: a tag that holds a chain commit holds every one
    below it). The tag, not the merge base: with two best merge bases
    GitHub names one, which may hold less. With none
    among them, a compare with the lowest chain row tells 0 from not
    known. 0: it holds no chain commit; NULL: not known yet. One sync
    places at most 20 tags this way, newest first; the rest are placed by
    the next reads (step 59 placed the stored 0s again). A commit is in a
    tag when its number is at or below the tag's `base_seq`. The first release
    is the earliest published tag that holds it. A tag whose name has no
    digit, or that was seen at another commit, is `moving` and never
    counts. A backport (cherry-pick) is "not contained": this goes by
    ancestry only. The row reads `unknown` when the commit is not on the
    stored chain, when a tag published after it landed has no place, when
    it landed before the list's complete time, or when its event was
    fetched (`events.fetched_at_ms`) after the last good read
    (`tags_success_ms`): both on Git Console's clock, as GitHub's can run ahead; `unreleased` only otherwise. A failed read keeps the
    stored list and sets `tags_error`.
    What waits to ship on a branch is read from the same rows,
    with no host call: the chain's top number less the `base_seq` of the
    release placed highest (the latest published at one place; never a
    moving tag, never one with `base_seq` 0 or NULL), and when the commit
    one above that place landed. It is not known when the list was never
    read; when the repo's newest landed commit in reach (30 days; events
    stay 90) has no `main_chain` row, or its event was fetched after the
    last good read (`fetched_at_ms` against `tags_success_ms`): a failed
    read after a landing leaves the chain below the tip, and a walk below
    the chain (rule 39) can move the chain to the tip without a read; when
    a release with no place was published after the oldest waiting commit
    landed; when the list is complete only from after that landing, or
    that landing is not stored; when no release has a
    place above 0, or only one from before the reach and the landing after
    it is not stored (rule 114); and when
    nothing landed in reach, since the sync then reads no releases. A
    row's time to release is its first release's `at_ms` less its landing,
    for `releases` only, and only when not negative.

21. What changed since a red workflow was green, read from
    `workflow_runs` and `main_chain`, with no host call. A workflow's result
    on a commit is its newest finished run that passed (`success`,
    `neutral`) or failed (`failure`, `timed_out`, `startup_failure`).
    Cancelled, skipped and unfinished runs are no result, so that commit
    joins the range (LUCI's blamelist). From a red commit, the walk goes
    back over red results to the last green one; the range is the commits
    after it, up to the first red one. The walk stops at runs created
    before both runs lists are complete: past that, "no green run stored
    since <date>", and no range. "Green again" is the first green result
    after the commit whose run had no failed attempt (`failed_attempt`).
    A green result before it after a failed attempt is "passed on retry
    at" that commit: a re-run of the same code is no fix.

22. Blobs for diff syntax colour (schema step 13). `blobs` holds
    a file's text at the head by its object ID, or that it is `binary` or
    `too_large` (GitHub sends at most about 512 KB of text). A blob's
    content never changes: a stored row is never updated. A blob is stored
    only while a stored diff names it, and goes in the same transaction
    that stores a diff that no longer names it. A failed read stores
    nothing. The old side of a file is not stored: it is the new text with
    the hunks undone (`diff::sides`), which also checks the text against
    the diff.

23. Revert links (schema step 14). Each landed commit keeps the commit
    its message reverts (`reverts_oid`): the 40/64-hex ID after "This reverts
    commit", from its own message or, for a merge, from its merged branch tip's
    (cli/cli#14462 was merged with a merge commit whose own message names
    nothing). Only the ID is stored, never the message. A link shows only to a
    commit on the stored branch (a landed row or the main chain).
    `reverts_known = 0` marks rows from before the step, rows whose message
    names a revert that Git Console cannot read for sure
    (`landed::revert_names`), and rows whose PR or title GitHub did not
    answer for yet (rule 117). Their own link is unknown.
    - A line is read only where git and GitHub write a revert: at indent
      0, after the squash body's `* ` bullet, or at the bullet's indent of
      2 spaces. There, "This reverts commit " at the line's start and one
      whole 40/64-hex ID is the link. Each other revert at such a place is
      not known: an ID that is not whole (`This reverts commit 85d0447.`,
      cli/cli 5a46c1c; also one in backticks), or words after a PR's
      number ("Reverts #12 partially"). "Reverts owner/repo#12" and
      "Reverts #12" name a PR, whose commit GitHub is asked for (rule 117;
      the revert button writes it in the PR body, and a squash can take
      only that, microsoft/vscode 503e5dc). One of the unclear ones
      makes the whole message not known, also beside whole IDs: it can be
      one more revert. Two or more whole IDs (a squash of several reverts,
      vscode 9269826) revert each of their commits (rule 97). A line
      elsewhere (`- `, `> `, a deeper indent, a tab, or the words inside a
      sentence) names no revert.
    - For a merge, its own message and its merged branch tip's count as
      one. A revert-button PR merged with a merge commit whose message
      holds the PR description ("Reverts o/r#11" in the merge, the whole
      ID on the tip) names both: one commit when they agree, two when not.
    - While a landing with an unknown link and no chain row is stored,
      "reverted by" is unknown on every row of its repo, never "none": its
      place is not known. A landing with a chain row leaves that to the
      chain (rule 90): its gap makes only the changes below it not known. So it is for a commit below one of the chain whose
    message was not read (rule 90).
    One placement says where a landed change stands (`LandedRow::placement`, `landed::RepoReverts::state`): its first
    release (rule 20), `reverted`, or not known. Landed and its release
    heads, the PR's journey and its Landed line, `pr status`, `:xray path`
    and the issue path (`docs/specs/issues.md`, "Ship") use it, so they
    give one answer. Only commits up to the claim's end matter: the
    release's place on the chain for "in v1", the tip for "unreleased" and
    "reverted".
    - in a release: no commit up to its place reverts the change, and the
      message of each was read. A revert above that place leaves the
      change in the release; `reverted_by` says it beside. When that
      revert was itself reverted, `reverted_by` is unknown: the change can
      be reverted again. The release of a reverted change is the
      first published whose place is at or above the change and below the
      lowest revert, and `release` names it: one published earlier (a
      nightly) can hold the change and its revert.
    - reverted: a commit reverts it, every release that holds it holds a
      revert too (or there is none), and the message of every chain commit
      after the lowest revert was read. No release holds the change, and no
      release head names its issues.
    - not known: a change reverted that a release may hold without the
      revert (one not placed yet, a list cut or read before the change, or
      an unread commit below it); one in a release cut from a branch (its
      commit is not on the chain) and published after the revert landed,
      which may hold a backport of the revert; a revert that was reverted; a
      revert off the chain; a
      revert with an unread commit after the lowest one, which could undo
      it; and a
      release (or "unreleased") with an unread commit below the claim's
      end. "No releases" and a release not known claim nothing, and stay.
    `LandedRow::release` is the first release of any kind that holds the
    commit by ancestry, also after a revert; `LandedRow::ship_prerelease`
    says whether a stable release ships the change. A change that is in no release has no
    time to its release (`released_after_ms`). A release head is `whole`
    only when no change below its place is "not known" in one of these ways.
    Limits: a tag seen at another commit counts as moved and places
    nothing (rule 20); a monorepo's tag of another product counts as a
    release of every product; and a revert made only on a release branch
    (none on the default branch) is not seen. The reverts of a repo and
    its unread chain commits are read once per read (`all_reverts`), from
    the stored landings and the chain (rule 90).

24. PRs an organization keeps from the token (schema step 15).
    SAML single sign-on, OAuth-app access restrictions and an IP allow
    list hide some PRs from a search: GitHub sends the rest, a `null` per hidden PR and a
    FORBIDDEN error for each. The fetch keeps the rest, is incomplete (it
    prunes nothing), and stores `hidden_count`, `hidden_why` (our words
    only; it reaches the log) and `hidden_hint` (what to do, with the org
    or the authorize link) in `sync_state`. The next good fetch replaces
    them; a failure keeps them with the data they describe.
    `sync_state.last_read_all` (schema step 31) says whether the
    fetch read every page, in one stable walk under the host's cap. With
    hidden PRs, those are then the only ones missing: rule 6 drops the
    unseen members the token can read, and alerts and snoozes count the
    search as whole (`SyncStatus::complete_for_token`). The schema
    refuses a complete fetch that did not read every page. NULL: stored
    before step 31, not known.

25. CI history expires (schema step 16). From 2026-10-01 the host
    deletes checks, runs and statuses older than a repo's retention.
    GitHub answers for such a head as for a head with no checks, with no
    error (fixture `pr_detail_cli_11149_expired.json`).
    - A PR's CI only moves forward: an answer with no checks, or one that
      does not say (`ci_known = 0`), for the head a stored state belongs to
      keeps that state and `ci_at_ms`, when it was seen. The same holds for
      the stored checks (`pr_detail_state.checks_at_ms`).
    - "No checks" holds only while the head (`head_at_ms`, its commit
      date) is younger than the repo's retention; else it reads unknown.
      The same holds for a landed commit's "no runs".
    - `repos.ci_retention_days` is read once a day per world repo
      (`/repos/{o}/{r}/actions/permissions/artifact-and-log-retention`).
      NULL after a check means the token may not read it (a public repo
      you do not belong to answers 403, and so does an organization that
      asks for single sign-on). A refused token (401) is no such answer: it keeps what is stored and stops the world sync, as it
      stops each later request. With NULL: what an old run proves (rule
      118), else 1 day, the minimum any repo can set. 90 days is the
      maximum, not a floor: a public repo may keep CI history for only 1
      day.

26. Checks and waiting workflows (schema step 18).
    - GitHub's rollup `state` depends on the query. Asked alone, as the
      list asks, it counts only the newest run of each check, as the merge
      box does. Asked next to `contexts`, it counts every run: a cancelled
      run that a newer run replaced makes it FAILURE. The PR detail
      therefore reads the contexts through the alias `ci`, and stores the
      rollup asked alone, so opening a PR never changes its CI state.
    - `pr_checks.event` holds the event of a run's workflow. The PR view
      counts only the newest run of a check: same name, workflow and
      event (and app, rule 85); the higher run ID is newer
      (`core::checks::newest`, the rule of `gh pr checks`).
      `events_known = 0` marks checks stored before
      this step: nothing is dropped then. The PR detail reads every page
      of contexts (at most 20).
    - The rollup ignores workflows that wait for a maintainer's approval
      (check suites `ACTION_REQUIRED` with no runs): a head whose tests
      never ran reads "passing". `waiting_count` holds them for
      `waiting_head`, read at `waiting_at_ms` while the rollup was
      `waiting_rollup`; NULL: more than 100 suites, not counted. They
      apply only while the row's head is `waiting_head`. With some
      waiting, "passing" and "no checks" read "expected"
      (`PrDetailsView::ci`); failing and pending stay.
    - "Passing" and "no checks" show only with an answer: the
      stored read is for the row's head, and it found the rollup the row
      shows (`waiting_rollup`). A read that found another rollup answers
      nothing, also a newer one: a workflow that was just approved no
      longer waits and did not run yet. Until then the row's CI is
      unknown, "not checked", in every reader of the row and in every
      process: the list, `:next`, the CI board, filters, the CLI and MCP.
      One exception settles a row that keeps a state whose CI history
      GitHub deleted: the check found no rollup, the list also
      read none after it saw the state (`ci_at_ms` is older than
      `detail_fetched_at_ms`), and the check is not older than that
      sighting. The rule is one SQL expression (`approval_answered!`), for
      what shows and for what is due. No schema step: an answer an older
      Git Console stored still counts.
    - A linked PR (`issue_fixes`, and the PRs in `issue_links`) has GitHub's
      rollup and, from step 94, the head it is of. Its CI is
      that of its own `pull_requests` row (by node ID) when that row's CI
      was read (`ci_at_ms`) at or after the links: the newer read decides.
      Else the approval check of the links' head answers when it found
      the links' rollup (`waiting_head`, `waiting_rollup`;
      `read::linked_ci`), as it does for the row's own view (step 94).
      Else the rollup shows, and "passing" and "no checks" are unknown,
      "not checked" (`ci::linked`): a check of another head, or links
      with no head, say nothing of it.
    - A check can come before GitHub made a push's suites: it finds
      no checks and none waiting, and the rollup stays so when every
      workflow waits. Such an answer of an open PR's head is due again,
      once, 2 minutes after the PR's `updated_at_ms` (a push moves it)
      unless it started after them (`SETTLES_MS`). The row shows "no
      checks" meanwhile. An answer from then on is final for its head: a
      process that made one does not ask again after a later update, such
      as a comment (memory of the process, no schema step); another process
      asks at most once more per update.
    - An answer with `waiting_count` NULL leaves the row unknown, "not
      counted", for that head and rollup: more than 100 check suites (1 of
      about 1,600 open heads of 12 public repos, 2026-11-24), or a PR the
      host does not answer for, also asked alone (its suites reach GitHub's
      resource limits, or it is gone). It is not due again: to ask costs up
      to 5 queries. It replaces no answer for that head that tells
      something. A timeout, an answer without suites or a hidden PR stores
      nothing: the head stays due, after the others, one query of such
      heads in a sync.
    - With each section sync (rule 6), the rows that are due are read, 10 per
      query and 1 point each. First every row that is "not checked", also a
      closed or merged one, most recently updated first. Then open
      rows whose shown CI does not need the read: heads that still wait, and
      failing or pending heads with a new head or a rollup that changed since
      the read (a read right after a push can come before GitHub made the
      suites); of these the one not read for the longest goes first, so none
      waits for ever. 60 heads are read before the section's other reads (file
      lists, request times, links), the other "not checked" ones after them, at
      most 300 heads in one sync; the next sync goes on. Once the user
      shows another section or presses `r`, the reads end after the query that
      runs, and the next sync goes on too. Before each query Git Console asks
      the cache again what is due (another process may have checked it) and
      whether a rate limit holds. A query that fails for its own heads leaves
      them, and the next ones are read; a rate limit, a refused token, a
      network or a server failure ends the reads, and so do two PRs of one sync
      that time out alone (each takes 10 s). While a round of `R` is left, a
      section checks its first 60 heads only. On 287 ruff PRs the first sync
      took a median of 70 s and 40 points (44 s and 23 with the old cap of 60
      heads, which needed 5 syncs to check all; 3 interleaved runs each,
      2026-11-25). In the TUI, the first fresh rows after a section switch or
      `r` in the checks came after a median of 15 s and 16 s; with the checks
      before the other reads and not ended, after 59 s and 61 s (3 runs each).
      The PR detail reads them too. A read never replaces a newer one. A failed
      read keeps what is stored and does not fail the sync, but
      `sync_state.waiting_error` (schema step 23) keeps why, and the
      section's status line says it until a read works; the rows it did not
      read stay "not checked". A rate limit holds every section's next sync, as
      after a failed search. Each suite's run count is a lookup of its own: a
      batch GitHub stops at its resource limits is read again in halves.

27. Why a PR waits (schema step 19). `pr_detail_state.merge_json`
    holds what the detail answer said about merging (`merge::MergeFacts`):
    `mergeStateStatus` and `mergeable` verbatim, the merge-queue entry
    (position from 1, state, estimate), and the base branch's rules:
    required checks and approvals from branch protection
    (`baseRef.refUpdateRule`) and rulesets (`baseRef.rules`) together, and
    whether threads must be resolved. Both can be read without write
    access. NULL: not asked (a snapshot from before this step).
    - Whether auto-merge is on (`MergeFacts::auto_merge`): the
      detail's `autoMergeRequest` (`null`: off; on with `enabledAt`). JSON
      only: no schema step. Facts stored by an older build have no such field:
      not known, never off. A fact that did not ask writes no field.
    - Each required check keeps its source (`BaseRules::checks`):
      a ruleset's check names the app it takes (`integrationId`: `app`
      with the app's database ID, as `pr_checks.app_id` holds it; `null`:
      `any`). Branch protection names its app only to admins in GraphQL
      (`branchProtectionRule`) and in REST (`branches/{b}`, one more
      request per read), so its checks are `unknown`. JSON only: no
      schema step. A snapshot stored by an older build has no `checks`: each
      name is `unknown`.
    - The state comes from GitHub only. CLEAN, HAS_HOOKS and UNSTABLE are
      "ready"; a queued PR is "in merge queue" (its state stays UNKNOWN);
      BLOCKED, BEHIND and DIRTY are "blocked"; UNKNOWN and values Git Console
      does not know are "unknown", never "ready".
    - `merge::waits` explains a blocked state from what else Git Console stores:
      draft, conflicts, behind, the newest run of each required check
      (failing, not reported yet, running), workflows that wait for
      approval, the review decision, and unresolved threads when the rules
      require resolving them. Nothing that explains it is `unexplained`.
      A part Git Console does not know for the row's head claims nothing; the
      facts count only while the snapshot is for the row's head.
    - GitHub computes the state lazily: an open PR whose state is UNKNOWN
      is read again after 5 s, at most 3 times in a row.
    - GitHub's word first (`merge::required`, rule 86): a check whose
      read asked `isRequired` counts when GitHub says `true` and never when it
      says `false`, whatever the rules below say. A check GitHub marks `true`
      that no rule Git Console read names (a rule Git Console cannot read, or
      rules listed in part) counts too, under its own name: its failure is
      `required_checks_failing`, its run `required_checks_pending`. A check not
      asked (NULL) counts by the rules below. "Not reported" still comes from
      the rules only: `isRequired` exists only on checks that reported. A rule
      has reported when a check it takes by its source did. For a bound or a
      branch-protection rule, a check GitHub marks `false` does not report it
      (the rule is bound to another app: GitHub waits for another check). A
      rule that takes any source has reported with any check of its name, also
      one GitHub marks `false`.
    - `ci <PR>` gives GitHub's word only for checks of the row's head;
      checks of an older head (`checks_stale`) say `null`, as for the
      rules.
    - Which runs count for a required check not asked (`merge::required`). Each rule of the name counts on its own, and the name fails
      when one rule fails, else is not reported when one rule has
      nothing, else runs when one rule runs:
      - `any` or `unknown`: the newest run of each app with the name
        (rule 85). A failure of any app's run fails it; no run of the
        name is "not reported".
      - `app`: a run whose app is known counts only when it is that
        app; a run of another known app never counts, failed or passed.
        A check whose app is not known (a commit status, for which
        GitHub gives no app; a private app; a check stored before step
        85) counts by name, as in older builds and as rule 85 matches
        (grafana's `policy-bot` and home-assistant's `ha-bot` are
        statuses that rulesets bind to an app). With no counting run,
        the check is "not reported".
      - `ci <PR>` marks a check `required` the same way: GitHub's
        `isRequired` where the read asked it; else `true` for a
        check of an `any` or `unknown` rule's name, of a bound rule's
        app, or with no known app; `false` for another known app's check
        when every rule of the name takes another app.

28. Rows that look current but are not.
    - `section_members.last_seen_ms` is the start of the last fetch that
      saw the row in the section. The list reads it (`PrSummary::seen_ms`):
      older than the section's `last_synced_at_ms` means the last sync
      did not see the row (it was incomplete, so it removed nothing). The
      row stays, dim, with `[not seen 3h]` (its title tag), and the status line counts
      such rows. `:next` does the same for a row that the last sync of a
      search that gives one of its reasons did not see, since that reason
      may be gone;
      `gic next` gives `not_seen_since_ms`.
    - A backward clock step (a VM resumes, a wrong clock is corrected)
      leaves stored times in the future. A stored time more than
      `time::CLOCK_STEP_MS` (15 min) after a fetch's start means the clock
      stepped: the fetch counts as the newer news for the section, the
      details, the detail snapshot, the diff, the repo (a rename), the
      "since your review" result, a workflow run (a re-run's state) and a repo's event sync and its error, and the section's last attempt moves back with it. The session ignores a stored last attempt, claim
      or wait that lies further ahead than any real one can (`sane`).
      The same rule decides a section's error: a failed sync
      after a step is stored and shown, and a good sync after a step
      clears the error. A failure keeps the later last attempt, because
      a last success after the last attempt is refused (the trigger
      above); a success that starts within 15 min before that time
      keeps the error.
    - A re-run keeps its run ID and its place in the runs list, so page 1
      answers 304 while a re-run further back changes.
      `landed_sync.runs_full_ms` (schema step 20) is when both runs lists
      were last read to the end. While a stored run in reach failed or has
      not finished, the lists are read without ETags after
      `landed::RERUN_EVERY` (15 min).
    - Else a list that changed is read down to the first page on which every
      run stands as it is stored (status, conclusion, attempt): the
      runs below it are stored as the last read left them. Such a read is not
      a whole one (`runs_full_ms` stays), and it leaves the list's start and
      kept start.
      A run that changed below it shows with the next whole read. The read
      stops only while a run of that list stays failed, cancelled or
      unfinished after it: then a whole read is due within `RERUN_EVERY`, and
      the read that settles the last such run goes to the end. So a change
      below the stop shows at most 15 minutes and one sync late. A whole read
      after now (a clock step) counts as none.
    - The merge queue's list of a repo that stores no queue run in reach is
      asked with the releases (`TAGS_EVERY`, 15 min, and after each new
      landing), in a whole read, and once when a landing's runs have appeared
      (`RUNS_APPEAR_MS` after it), since its Actions time waits for that read.
      Not asked is not read: `queue_read_ms` stays. So the first queue runs
      of a repo that turns its queue on show up to 15 minutes late.
    - What a runs list says (schema step 91; each of these once for
      the push list and once for the merge queue's):
      `*_since_ms` is the newest read's own start. A read stops at
      `MAX_RUN_PAGES` (500 runs), and is whole from now back to it.
      `*_kept_ms` is where the list as stored starts. A read that holds a
      run of the stored list is one list with it, so the stored start stays
      (no run between them is removed), but never below a run that had not
      ended: no read brings that one again. One that holds none leaves a
      gap: the list starts at the read's own start. An unchanged list, a
      failed read and an old copy move neither.
      `*_read_ms` is when the list last answered. An answer that it did not
      change (304) counts: the list then is the stored one, and a new run
      would be on its first page. An old copy that Git Console can see, a failed
      read and a sync that did not ask (no landing in reach) do not count.
      An old copy that holds the newest stored run looks like a list that
      did not grow: it counts, and a run it lacks shows with a later read.
    - A commit is covered (`landed::Covered`) when it landed after the kept
      start, and the list was read `RUNS_APPEAR_MS` (10 min) after the
      landing: its runs appear later than it (2 to 25 s on 9 public repos,
      and once 252 s; 2026-11-25). "No runs" needs both lists, for `ci` as
      for the Actions time, and that the host still keeps the commit's CI
      history (`Retention::may_have_expired`: an unread retention is one
      day, or what an old run proves, rule 118). Else it is not known. A run that goes on is shown at once; a time
      waits for the 10 minutes, as another run can still appear.
    - Past the retention that GitHub told, a commit has no Actions time and
      its window counts it as `expired` (`CiTiming::kept`, the one rule of
      the row, the window and the journeys), also with a green run stored:
      a list read after GitHub deleted some of the commit's runs holds the
      rest, and nothing stored tells such a read apart. `ci` still says what
      its stored runs say.
    - A run cancelled before a job started is no result for `ci` (rule 64).
      A commit with a cancelled push run, before a job started or after, has
      no Actions time, whatever its other runs say: its CI did not run
      whole. So the time does not change while Git Console reads the job counts.
    - Below the newest read, a run that is run again later is not seen: its
      commit keeps its first attempt's time and outcome. So the red streaks
      and Health go by `*_since_ms`, the newest read's own start, and say
      `null` below it.
    - GitHub's runs list sometimes answers from a copy days or weeks old
      (community discussion 206725). A stored run's state never
      goes back: the upsert's `WHERE` refuses an older attempt, and an
      ended attempt (`completed`) changes only to a higher attempt (a
      re-run). An answer whose newest run is older than the newest stored
      run of the same event in its reach is an old copy: its runs, ETag
      and reach are not stored, the lists do not count as read to the
      end, `last_success_ms` stays and `last_error` says why (no host
      text), so `:landed` counts the repo as failed to sync. The next
      sync reads the list again with the stored ETag. A newest run that
      the repo deleted also reads as an old copy until a newer run
      starts.

29. Cache upkeep. The cache holds private-repo text, and every
    process keeps one connection open for its whole run.
    - `journal_size_limit` (`cache::WAL_LIMIT_BYTES`, 4 MiB): the WAL
      shrinks back to this after a checkpoint. Before, it stayed at its
      largest size (5 MB beside a 2.3 MB cache after a few big syncs).
    - The process that syncs a section empties the WAL after the write
      (`wal_checkpoint(TRUNCATE)`), without waiting: when another process
      reads, a later checkpoint does it.
    - Retention means the text is gone: `secure_delete` overwrites
      deleted rows and freed pages. Manual and daily pruning use the same
      transaction. A prune that deleted PR rows rewrites all search indexes
      (FTS5 `optimize`), which drops the deleted
      rows' terms, then empties the WAL. About 1 s at 10,000 PRs, at most
      once a day. Schema step 22 used FTS5 `secure-delete` instead; step
      25 turned it off: it made a sync that changes 50 bodies in a
      10,000-PR cache take 0.5 s, and 2 s with the trigram index.
      Text an edit replaced stays in the index until the next prune. A
      prune that deleted no PR or issue row merges at most 1,000 pages of
      each index, each in a transaction of its own after the prune's (FTS5
      `merge`, negative: an `optimize` in steps), so the daily
      one brings an index of some thousand PRs back to its live size in one
      or a few days: a changed title indexes the body again, and the old
      copies made two indexes of 900 PRs 5 times as large. The file keeps
      its largest size (no `VACUUM`): after 80 rewrites of 900 titles, one
      a day, 66 MB, and 147 MB without the merge; the step took a median of
      0.2 s, at most 0.8 s. An index whose merge fails (another process
      holds the write lock, a broken index) stops no other index; the
      failure is logged, and the prune stands with its count. The next
      day's prune merges again.
    - The bundled SQLite must be 3.51.3 or later: older ones can corrupt a
      WAL database when two connections write or checkpoint at once
      (`the_bundled_sqlite_is_safe`).

30. Native stacked PRs (schema step 29; GitHub's stacks are a
    public preview). The list and the detail read `stack { number size
    baseRefName }` and `stackEntry { position }`; the detail also reads
    the layers (`entries(first: 50)`: position, number, state, draft).
    - `pull_requests.stack_*` are written with the details, by fetch
      start: adding a PR to a stack does not move its `updatedAt`
      (cli/cli#14451). An answer without the fields keeps them.
    - `stack_known = 0`: not read yet (rows from before the step), which
      is not "in no stack". `stack_known = 1` with no number: in no
      stack. The schema refuses a partial place and a position outside
      `1..=stack_size`.
    - `pr_detail_state.stack_json` (`stack::Layers`): the layers as the
      last detail read got them, with the stack's number and size. They
      count the layers below a PR only while they match the stored place,
      and only when each position below was read; else "unknown".
    - An answer whose stack and entry disagree leaves the place unknown
      and does not fail the fetch.
31. Read by the viewer (schema step 30). The list reads
    `isReadByViewer` (1 point, as before; measured 2026-10-02).
    - `pull_requests.read_by_viewer` is ordered by its own fetch start,
      `read_by_viewer_at_ms`: reading a PR does not move its `updatedAt`,
      and the PR view's detail fetch does not ask for it, so the details'
      time would hold back a list fetch that started just before. An
      answer without the field keeps it; `null` makes it NULL. The schema
      refuses a flag without its time.
    - It follows the notification thread: 1 can also mean "no
      notification". Only 0 says something: activity the user has not
      read. NULL: not read yet, or GitHub did not say.
32. What reviewers said (schema step 32). GitHub's
    `reviewDecision` is `null` when the base asks for no approval, also
    after approvals (hashgraph-online/hol-guard#3537 was `null` with an
    approval while a ruleset asked for one). `latestReviews` keeps each
    person's last review, so a reply after an approval reads "commented"
    (cli/cli#14475). The list reads
    `latestOpinionatedReviews(first: 20, writersOnly: true) { totalCount
    nodes { state author { __typename } } }` (with the author's type); the detail reads the same field (`first: 100`) with author,
    time and text. Both still cost 1 point (dry run,
    2026-10-04). Open threads do not change the decision
    (deepmodeling/abacus-develop#8074).
    - `pull_requests.approvals` and `changes_requested` count them. They
      are written with the details, by fetch start, also by the insert.
      An answer without the field keeps them. One that cannot say (a list
      cut by `first`, a state new to Git Console) keeps them while the PR's
      `updatedAt`, its head and GitHub's decision stay: the list
      asks for 20 opinions, the detail for 100, and each list read erased
      what the detail said. When one of them moves, both are NULL until a
      read says them. So they are where GitHub gives no decision: the
      counts alone then say "approved". A submitted review moves
      `updatedAt` (cli/cli, astral-sh/ruff, kubernetes/kubernetes,
      2026-12-10: 13 of 116 PRs had the time of their last review, none
      an earlier one). Of 299 dismissed reviews none was later than
      `updatedAt`, but none was the last event of its PR, so that a
      dismissal moves it is not shown. NULL: not read yet, or
      no answer could say. The schema refuses one without the other and a
      negative count.
    - `pr_detail_state.opinions_json`: `{ "total": n, "reviews": [...] }`
      as the last detail read got them; each review as in `reviews_json`
      plus its `body`. NULL: not asked (a snapshot from before the step).
    - A `null` decision with unknown counts shows as unknown, never as "no
      review required". The PR view says "not required" or "no review
      required" only for an open PR whose base rules were read whole and
      ask for no approval.
33. Size and conflicts (schema step 33). The list fields (search
    and `BY_IDS`) and the detail read `additions`, `deletions`,
    `changedFiles` and `mergeable` (`MERGEABLE`, `CONFLICTING`, or
    `UNKNOWN` while GitHub still computes it). The search stays at 1
    point (dry run, 2026-10-04), but a 25-PR page took about 0.45 s
    longer (median of 8: cli/cli 2.33 to 2.79 s, zephyr 2.89 to 3.35 s).
    - `pull_requests.additions`, `deletions` and `changed_files`, with
      `size_head` (the head they were read for) and `size_at_ms` (the
      fetch start). All three or none; no count below 0.
    - `pull_requests.mergeable` (`mergeable`, `conflicting`, `unknown`),
      with `mergeable_head` and `mergeable_at_ms`. `unknown` is GitHub's
      answer (still checking); NULL is "not read" or a value new to Git Console.
    - Written with the details, by fetch start, also by the insert. An
      answer without the fields keeps them. A read shows them only while
      their head is the row's `head_sha`: after a push they are unknown
      until a fetch reads them for the new head.
    - One `mergeable`: the list and the detail both write the row, and the
      newest fetch start wins. `merge_json` keeps the detail's value
      verbatim; the merge line and `pr status` take the row's value, and
      the detail's only for the same head while the row has none (a cache
      from before this step).
    - The list marks only a conflict on an open PR; still checking or not
      read is `?`, and "no conflicts" gets no mark. The PR view says "no
      conflicts with <base>" only from GitHub's `MERGEABLE` for the head.

34. Viewed marks (schema step 34). GitHub's "Viewed" checkbox
    per file, for the viewer: `PullRequest.files(first: 100)
    { nodes { path viewerViewedState } }` with the PR's `headRefOid`,
    1 point per page (dry run, 2026-10-05), at most 30 pages. The
    diff's `V` sets marks on GitHub; the cache holds only what
    a read brought: marks that wait to be sent are in memory, and after a
    send the marks are read again.
    - `pr_viewed`: the head the marks are for, `complete`, and the read's
      start time; `pr_viewed_files`: one row per path, `viewed`,
      `unviewed` or `dismissed` (changed since viewed). The schema refuses
      any other state.
    - A complete read, or a read of another head, replaces the set; a
      cut read of the same head sets the marks it read and keeps the
      others (rule 108). The file list of the same read goes into the
      same transaction. An older read changes nothing, unless the
      clock stepped back. A failed read changes nothing. A head that
      moves between pages fails the read. The marks have their own fetch
      time: storing a diff keeps them.
    - A path with no row is unknown, never "unviewed": not read yet, a
      list cut at 3,000 files, or a state new to Git Console (then `complete` is
      0). The diff shows marks only when they are for its own head.
    - The diff reads them after it shows (user lane), and on `r`.

35. Conversation and hidden comments (schema step 35). The
    detail reads the PR's last 50 conversation comments
    (`comments(last: 50)`) and, for each comment, `isMinimized` and
    `minimizedReason`. The detail query stays at 1 point (dry run,
    2026-10-05) and took 0.1 to 0.2 s longer (median of 8 interleaved
    runs: nodejs/node#65794 1.63 to 1.82 s, rust-lang/rust#146369 1.86
    to 1.94 s).
    - `pr_detail_state.conversation_json`: the comments (ID, author,
      bot, body, time, hidden and why) oldest first, and the host's
      count. One detail read replaces it. NULL: not asked (a snapshot
      from before this step), which is not "no comments".
    - It also holds `reviews` (no schema step for them: the
      column holds any object; the digest `:next` reads is rule 83): `{total, items}`, the PR's last 50 sent
      reviews with their text (`reviews(last: 50)`), oldest first, each
      `{author, kind, state, body, at, minimized}` (`at`: GitHub's
      `submittedAt`). A pending review (only its writer sees it) is
      left out of the items and of `total`. No `reviews` key: not asked
      (a read from an older build), which is not "no reviews". `:next`'s
      `asked` reads them with the comments; the read code refuses an
      item with a field missing. The detail query stays at 1 point
      (dry run, cli/cli#13899, 2026-11-18), and a batch of 20 at 23
      points, as before.
    - `review_comments.is_minimized` and `minimized_reason`: NULL when
      stored before this step (not known). A reason only on a hidden
      comment.
    - A hidden comment keeps its text. The PR view says why it is
      hidden and shows the text only with `b`.

36. Older events (schema step 36). A sync that stops at 10
    pages keeps `event_sync.older_cursor`: the cursor of the page after
    the oldest event it read. Later syncs read on from there, at most 20
    pages per repo per sync, until the history reaches 30 days (what
    `:landed` shows). Each read is one transaction: the events, then
    `complete_since_ms` (only lower) and the new cursor (NULL when the 30
    days are complete or the repo's history ends). It changes the state
    only if the state is still the one it started from. A failed read
    keeps the events, `complete_since_ms` and the cursor; it records the
    error as any failed sync does. A sync that stops at 10 pages again
    (a gap after a busy time) moves the cursor to its own end: the read
    goes on below the gap. NULL with `complete_since_ms` newer than 30
    days: stored before this step; the read starts at the newest page.
    The cursor holds a time and an event ID, so it stays valid.
37. Changed files, change areas and overlap (schema step 37).
    Each open PR's changed files, for change areas and the overlap map.
    - Read in a query of its own, never in the section search:
      `nodes(ids:) { … on PullRequest { id headRefOid baseRefName
      changedFiles files(first: 100) { totalCount nodes { path additions
      deletions changeType } } } }`, 50 PRs per query, 1 point (dry run
      and live, 2026-10-06; 100 zephyr PRs took 2.5 s, median of 4). In
      the search the same field was within noise (cli/cli 3.48 against
      3.52 s, zephyr 4.07 against 4.20 s, median of 8 interleaved), but
      the search reads every PR at every sync, and this read only PRs
      with a new head or base.
    - A section sync reads, after the waiting workflows and in the
      background lane, the lists of its open PRs whose stored list is
      not for their head and base: at most 200 per sync, newest update
      first. The PR view reads the whole list of the open PR (up to
      3,000 files) through the Viewed-marks query (rule 34) when no list
      is stored for its head, or a cut one; the same pages store both.
    - `pr_file_lists`: the head and base the list is for, `listed` and
      `total` (the larger of `files.totalCount` and `changedFiles`;
      `listed` below `total` is a cut list), `areas_json` (the change
      areas of the listed files, so the list reads them without the
      files) and the read's start time. `pr_file_list_files`: one row per
      path with `additions`, `deletions` and `change_type` (NULL: a kind
      new to Git Console). The schema refuses `listed` above `total` and any
      other change type.
    - Each list replaces the PR's stored one in one transaction (a batch
      is one transaction), unless the stored one was read later (and the
      clock did not step back), or is longer for the same head and base:
      a cut list never replaces a whole one. A failed read changes no
      list; `sync_state.files_error` says why, and the overlap map shows
      it. A PR the answer leaves out (gone, or kept from the token by an
      organization) keeps its stored list, which is unknown once its head
      moves. A `null` file makes the list cut.
    - A read shows a list only while its head and base are the row's
      `head_sha` and `base_ref`: a push or a retarget makes it unknown.
    - Change areas (`crate::files`): per file one area, in this order:
      `ci` (`.github/workflows/`), `generated` (the list of rule 34's
      diff, `diff::generated`), `tests` (test folders and test file
      names), `docs` (doc folders and Markdown, reStructuredText and
      AsciiDoc files), else its folder, two levels deep.
    - Overlap (`crate::overlap`): open PRs in a section ("my world"),
      grouped per repo and base branch; a group is a set of PRs and the
      paths every one of them changes. A PR whose list is cut, not read
      for its head and base, or whose head or base is not known, is
      "not known", never "no overlap". The PR view says "no file in
      common" only when its own list and every other list are whole.
    - Numbers (release, 1,000 open PRs of 100 files, 400 groups,
      `overlap_of_a_thousand_prs_reads_fast`): the map read 26 ms, one
      PR view 26 ms, the section list 5 ms; storing 1,000 lists 290 ms.
38. Richer flow rows (schema step 38). `landed_commits.pr_title`
    and `pr_author`: what the merged-PR read (or the commit's associated
    PR) said, stored with the PR link; the schema refuses a title without
    a PR (`pr_state = 'pr'`) and an author without a title. NULL: stored
    before this step, or no PR; the read then takes the title and author
    of the cached PR, if any. They go with their commit when it is pruned.
    `workflow_runs.started_at_ms` and `updated_at_ms`: the runs list's
    `run_started_at` and `updated_at`, verbatim times. `failed_attempt`:
    the attempt Git Console had stored as failed (`failure`, `timed_out`,
    `startup_failure`) when the same run came back with a higher attempt;
    it must be below `attempt`, and a later re-run keeps it. It is the
    only evidence for "passed on retry": the runs list shows only the
    newest attempt. Since step 64 a landed sync also reads the earlier
    attempt of a re-run that Git Console did not see fail (rule 64). Indexes `pr_commits (oid)` and `pull_requests
    (repo_db_id, head_sha)` link an event to its PR by the pushed commit.
    A feed reads these links, and a landed row's runs and reverts, for
    all its rows in one statement each, not one per row.
39. Landings deeper than one walk (schema step 39). One sync of
    a repo reads at most 10 history pages (100 commits each). A busy
    branch holds more in 30 days (vscode 2,450 commits, nixpkgs 16,475;
    2026-10-10), so a walk from the tip can stop above older landings.
    `landed_sync.frontier_oid` is where a later sync reads on: the
    commit of the event whose walk ran off the read, or else the
    oldest first parent read. The history below a commit never changes,
    so a later read from it (`object(oid:) { history }`, 1 point a page)
    is the same in every sync.
    - Each sync uses the pages the walk from the tip left (a walk that
      left events behind used all 10) to read below the frontier and map
      the `unreached` events in reach. A mapped event becomes `done` or
      `gone`; the frontier moves to where this read stopped. If the
      event this read began at runs off it again, the frontier moves to
      the last commit read, and that event stays `unreached`. The read
      of releases after it may read from the tip as before; those pages
      are outside the 10.
    - An event whose `before` is not on the first-parent chain (a merge
      pushed with the old tip as its second parent) lands its commits
      down to the next older landing, never past it.
    - A walk from the tip can also stop at the cap above the whole stored
      chain (over 1,000 commits since the last sync). The read does
      not say whether a force push replaced the chain, so the new chain
      takes its place, and the landings the old one held are below it:
      their release, red line and Health place are "not known". The
      frontier is then the lowest commit read, and the read below also
      goes on until the chain holds each landing in reach again
      (`LandedWork::off_chain`). Before, nothing read there again. A
      chain cut before this fix stays cut until `gic sync --full`.
    - The read stops, and the frontier is cleared, when every first
      parent of a page was committed more than a day
      (`landed::DEEP_SLACK`) before the oldest landing still to find, of
      an unreached event or off the chain: such landings are not on the
      branch. Events stay `unreached`; a landing that a force push
      dropped stays off the chain. It is also cleared when none is left
      to find, at the root, and when the repo no longer has the commit.
      So one cut costs at most 10 pages a sync, and in all the history of
      the last 30 days and that day, once.
    - The schema allows only a commit of the repo's `main_chain`
      (triggers on insert and update); deleting that row (a force push,
      a reset, a prune) clears it. The prune keeps the frontier's row.
    - The first-parent chain read below the stored chain goes under its
      lowest row, if that row is still the lowest. When the numbers
      would reach 0, every row and every placed tag (`base_seq > 0`)
      moves up first, above the old top. Tags placed below the chain
      (`base_seq = 0`) are placed again at the next read of releases.
    - What the read below finds is checked against the tip in the same
      sync: the read of releases then reads from the tip, even with no
      release to place. A sync whose read resets the chain, or cuts it
      above the frontier, stores nothing it found below: those commits
      may not be on the branch any more. The frontier goes with its row.
      If the read of releases fails, the finds wait for a later sync.
    - PRs of these landings come from one search over their merge time
      (`is:merged base:<branch> merged:<from>..<to>`, 1 point and about
      0.8 s per 50 PRs), matched on the merge commit; the rest from each
      commit's associated PRs. The merged list (newest updated first)
      does not reach two weeks back on a busy repo.
    - A failed read below holds back nothing else of the sync: it
      is logged, the frontier stays, and the next sync reads there
      again. What is below stays `unreached` or "not known". Before, an
      old page that always failed kept every new landing out. A rate
      limit or a refused token stops the whole sync.
    - While a frontier is set, a landing that the chain does not hold is
      not known to be lost, also when it landed before a force push that
      dropped commits: the read below may still find it.
      It reads "not known", never `rewritten`.
    - A walk from the tip that leaves events behind also puts its chain
      under the stored one (pruned to the oldest landing), so its
      frontier is a chain row. Without a chain from the read of releases
      (it failed, or was not due), the walk's own chain is stored. While older events still arrive (the
      events read goes back 30 days over several syncs), each such walk
      uses every page; the read below starts after that.
    - A walk from the tip that leaves no event behind also puts its
      chain under the stored one, down to the oldest landing in reach
      below it, and no further. The first sync knows only the
      newest events (on oven-sh/bun, 300 events were one day), and the
      prune cuts the chain to the oldest landing it maps. Older events
      come later and are mapped from the tip; without this, they stayed
      below the chain, and the Health tab could not place them. A walk
      that maps nothing below the chain adds no rows there, so a release
      placed at 0 keeps its place. A landing stored below the chain
      before this goes on it at the next walk from the tip that reads
      that far.
    - Step 39 drops the `unreached` marks stored before it (they have no
      frontier): the next sync maps those events again, once.
40. A PR's head branch name (schema step 40).
    `pull_requests.head_ref`: GitHub's `headRefName` when
    `isCrossRepository` is false, asked in the list fields (search and
    read by ID) and the detail read, at no extra point. A fork's branch
    is not stored: its name (often `main`) is not a branch of the repo.
    The schema refuses a name without details (as for `base_ref`). It is written with the other details, in fetch-start order; a
    fetch that did not ask keeps it (`coalesce`). NULL: not read yet, or
    stored before this step. It is host text: the copy menu offers it
    only after `web::checked_branch`.
41. Whether the viewer may unresolve a review thread (schema step 41). `review_threads.viewer_can_unresolve`: GitHub's
    `viewerCanUnresolve`, asked in the detail read with
    `viewerCanResolve`, at no extra point. NULL: stored before this
    step. Threads are replaced whole at each detail read, so the INSERT
    sets it.
42. `:xray pr` (schema step 42): a PR as a tree of commits,
    files and threads.
    - `review_threads.commit_known` and `commit_oid`: the commit the
      thread's first comment was written on (`originalCommit`, asked
      in the detail read at no extra point). `commit_known` 0: stored
      before this step, or an answer that did not ask; not known, and
      the next detail read tells. 1 with no oid: GitHub names none. The
      schema refuses an oid without `commit_known`, and an oid that is
      not 40 or 64 lower-case hex digits.
    - `pr_commit_lists` and `pr_commit_list_commits`: the PR's commits,
      oldest first (`position` from 0), for the head (`head_oid`) the
      read saw on every page, with the read's start time. GitHub lists
      at most 250: `listed` below `total` is a cut list. Per commit its
      `headline` (host text), git author name, linked `author_login`,
      times, `additions`, `deletions` and `changed_files`
      (`changedFilesIfAvailable`; NULL: GitHub does not count them, not
      known, never 0). Measured on ratatui/ratatui#1997 (2026-10-23):
      1 point and 0.6 to 0.9 s for 8 commits.
    - A list replaces the stored one in one transaction, unless the
      stored one was read later (and the clock did not step back), or
      is longer for the same head and base (`pr_version_reads.base_oid`;
      no stored base is the same only as no base read): a cut read never
      replaces a longer one. A new base can make the list shorter under
      the same head (a retarget, or a lower layer merged into the base), and then the newer read wins. A failed read (a page
      that fails, a push between pages, 403, 429, a timeout, malformed
      JSON) stores nothing.
    - The TUI reads the list when the tree opens and the stored list is
      not for the PR's head and base (rule 70) or is older than 30 s, on
      `r`, and when a fresh detail of the open tree's PR names a new head
      or base. User requests
      use the user lane; a scheduled detail refresh keeps the background
      lane. If a cache read fails during this refresh, the tree shows the
      error and the session logs it. The stored commits stay unchanged.
    - `commit_file_lists` and `commit_files`: one commit's files
      (REST `commits/{sha}`, 300 a page, at most 3,000), by repo and oid,
      read when the user first unfolds the commit. Path, previous path,
      GitHub's `status` verbatim, `additions`, `deletions` (NULL: no
      count, rule 46); no patch.
      `complete` 0: the read reached GitHub's cap, so the list may be
      cut. A commit never changes: a whole stored list stays, and a cut
      one gives way only to one at least as long. Only a commit that a
      stored commit list of its repo names is kept; the daily prune
      (rule 7) deletes the others.
    - Reads: the tree is built from the stored list, the files read so
      far, and the detail's threads. Each thread is in exactly one node:
      under its commit and file; under a commit that is no longer in the
      PR (a force push) when the list is whole and for the PR's head and
      base; or under "commit not known" with why (no list yet, not asked,
      GitHub names none, the commit is not in a cut list, or the list is
      for an older head or base).
43. PR versions (schema step 43).
    - The commit list read asks, per commit, its CI rollup
      (`statusCheckRollup.state`, stored verbatim; NULL: no rollup, "no
      CI known") and its parents (count and first). On its first page
      only, it asks the PR's base, its creation, its force pushes and
      base changes (`timelineItems`, 100 at most; `filteredCount` is the
      count of those kinds, `totalCount` counts every kind) and its
      newest 100 reviews with the commit each was given on. Drafts are
      left out. One snapshot, one head check: a failed or partial read
      stores none of it. 1 point; timed in `github/src/commits.rs`.
    - All of it is written with the list, in its transaction, under the
      list's replace rules. A newer list read without it deletes the
      stored `pr_version_reads` row (its events and reviews go too). A
      read with fewer head force pushes than stored stores nothing: a
      timeline never loses one, so the answer came from an older copy.
      `facts_known` 0 or no `pr_version_reads` row: stored before this
      step; the tree shows the commits flat ("versions not read"). So
      that no stored answer stays for good, such a read a day after the
      first refusal (`refused_since_ms`) is stored all the same; quick
      reads of the same old copy (an agent polling `--sync`) stay
      refused. Only a read newer by its fetch start counts as a refusal
      (`refusals`); a stored read resets both.
    - Reads (`xray::Versions::derive`, in the cache read, off the UI
      loop): only push facts set a version boundary: a force push from
      the timeline, a `push` or `force_push` event of the PR's branch
      (only when `head_ref` is stored, that is a branch in the PR's
      repo, and only events from `event_sync.complete_since_ms` on; the
      store is whole only up to `last_success_ms`), and
      the PR's head. Activity force pushes are left out: the timeline,
      whole or the history is not known, holds every force push, also
      when its `after` was collected. Pushes after the list's read
      time, or after the last push that reached the head, are not the
      PR's. The branch's last event at or before the PR's creation names
      the opened state. A version is numbered only when its commits are
      known exactly (a force push, a push whose `before` is known, the
      opened state with that history, or the state a first force push
      replaced); other listed commits form unnumbered groups ("push
      boundaries not known"). A tip out of list order, a parent listed
      after its child, a numbered range that is not its tip's
      first-parent line down to the tip before it, or a cut timeline
      make the whole list one group. So does a push that merges a branch
      other than the base into a numbered version (a stacked PR, a side
      branch, a base other than the default branch): its commits sit
      where no place tells which push brought them. A merge inside the
      last unnumbered group changes nothing: a group claims no commits.
      A collected tip with every push since in the store is the next
      push's `before`. A tip not listed is
      replaced (in a whole list: a later force push; in a cut list: a
      force push names it as its `before`) or past GitHub's 250 (not
      placed). CI of a version is its head commit's own rollup, which
      does not count workflows that wait for approval. Reviews go to the
      version holding their commit; a review with no commit only inside
      a version whose start and end are known (the next push names its
      head as `before`, or the store holds every push in between; the
      head version lasts until the read); with more reviews than the 100
      listed, a version that started before the oldest listed one has
      `reviews_complete` false. "New since my review" uses
      `my_review_oid` and `my_review_at_ms`. Base changes and base force
      pushes are stored but not used yet (part 2), and a renamed head
      branch is not followed: the activity events of its old name are
      not read.
44. Two versions compared (schema step 44).
    - Keyed by the PR and both heads (`a` the older); a group of
      commits whose boundaries are not known is compared by its last
      commit. Two commits never change, so a compare stays with its PR
      (a deleted PR takes it along) and is read from the cache when the
      view opens; `r` reads it again. Each head's merge base is with the
      PR's base at the read (`base_oid`); a head that is its own merge
      base is in the base (a merged PR), so its merge base is NULL.
    - Written whole, in one transaction, only after every step of the
      read: a failed or partial read stores nothing. A stored compare is
      replaced only by a read newer by its fetch start.
    - `how` says how the files were read: `pushed` (one merge base, the
      newer head descends from the older): GitHub's compare of the two
      heads, with its counts, at most 300 files; a file GitHub gave no
      patch and 0/0 (a binary, a diff too large to show, and since step
      47 a rename or a copy with no patch) is `not_given`, never 0/0.
      `rewritten` (one
      merge base, an amend or a squash) and `base_not_known`: the two
      trees walked, at most 300 paths (`complete` 0 past that).
      `new_base`: the four trees (each head and its merge base, whose
      tree the REST compare names) walked together, reading only
      directories where the heads differ and a head differs from its
      merge base. A path is the base's only when each head holds the
      object its merge base holds there; a directory where that holds is
      one row (`is_dir` 1), not read. A submodule, or a path whose kind
      differs between a head and its merge base or between the heads,
      stays NULL (not known, never folded). At most 300 of the PR's paths
      and 300 of the base's. Line counts only for one merge base (after
      a new base, the PR's own change: rule 47); `from_base` only for
      `new_base` (the triggers refuse other rows).
    - Counts of a rewritten history come later, from the blobs, counted
      with `similar` (ADR 0021). A count fills only a file not counted
      yet whose path and objects are still the ones counted. A compare
      read again (`r`) keeps the counts of the same path and objects. A
      pair that takes more than 1 s to diff is "too slow to count" for
      that run and is not stored (it depends on the machine's load). A
      run reads at most 20 MB of blob text; a blob GitHub cut counts as
      512 KB. No blob text is stored. Each blob is read with its size
      (`byteSize`): text whose length is not that size is `not_utf8`
      (rule 46).
45. Who acted (schema step 45; founder decision:
    host facts only). Every query that reads an author asks GitHub's
    `__typename`: the PR, conversation comments, reviews, review
    comments, and (new in this step) the authors of
    `latestOpinionatedReviews` in the list. The list query stays at 1
    point (dry run, 2026-10-26) and took no longer (8 interleaved runs
    of 25 PRs: cli/cli median 4.17 s before, 4.15 s after; kubernetes
    1.28 s, 1.23 s).
    - `User` and `Mannequin` (a user from an import) are `user`; `Bot`
      (an app: Copilot, Dependabot, Renovate, CodeRabbit,
      `github-actions`) is `bot`. No account, or a type new to Git Console, is
      NULL: not known. Never read from a login, a name or a text: a user
      whose login ends in "bot" is a user (Project-Tick/MeshMC#9). GitHub
      gives a deleted account as the user `ghost`, so it is a user.
    - `pull_requests.author_kind` and `review_comments.author_kind`:
      'user' or 'bot', only with an account (`author_login`); written
      with the other PR fields and comments. The step sets them from
      `author_is_bot`: every query that stored a row asked `__typename`,
      only `Bot` set the flag, and the other types that write PRs,
      reviews and comments are users. A row with no account stays NULL.
      A fresh read makes a type new to Git Console NULL; the step cannot tell
      one from a user, but none is seen there: the 238 typed authors in
      the fixtures (2026-10-27) are 193 `User` and 45 `Bot`, and the
      live checks found only those two (GitHub's other `Actor` types,
      `Organization` and `EnterpriseUserAccount`, do not write PRs,
      reviews or comments).
      Stored reviews and comments (`reviews_json`, `opinions_json`,
      `conversation_json`) get `kind` (`"user"`, `"bot"` or `null`) in
      place of `bot` the same way; a read refuses another value.
    - `pull_requests.bot_approvals` and `bot_changes_requested`: of
      `approvals` and `changes_requested`, those by bots. Written with
      them, by fetch start. NULL: not known (an opinion's author GitHub
      gave no type for, or stored before this step: until the next
      read). Both or neither; never more than the count they are part
      of, never without it. The rest are by people.
    - GitHub's decision stays GitHub's: kyverno/kyverno#18298 said
      `APPROVED` with a Copilot approval alone (2026-10-26). The PR view
      adds who approved when a bot gave an opinion, `pr status` and
      `pr list` give `approvals_by_people` and `approvals_by_bots`, and
      `:next` does not call a PR approved (ready to merge) when only bots
      approved. Git Console makes no claim about whether GitHub counts a bot's
      approval toward a required count.
46. Honest counts (schema step 46).
    - A commit's file (`commit_files`) with no patch and 0 added, 0
      removed in GitHub's answer has no count: `additions` and
      `deletions` NULL. GitHub gives a binary, and a diff too large to
      show, that way (microsoft/vscode d412f89: 27 PNGs); it is never
      "no change". Only whether the answer had a patch is read; its text
      is not kept. (Step 46 kept 0/0 for a rename or a copy with no
      patch; step 47 makes it no count: a renamed binary that changed
      reads the same, and the answer gives no old blob to tell them
      apart.)
    - The step builds `commit_files` again. Stored rows kept no word of
      the patch, so a 0/0 row that is neither a rename nor a copy becomes
      NULL, as the same answer read now would; other rows keep their
      counts.
    - A compared file of a rewritten history whose blob GitHub sends as
      changed text (another encoding: git/git `t/t3900/ISO8859-1.txt` is
      15 bytes, sent as 24 bytes of text with replacement characters) is
      `no_count` `not_utf8`, never counted; its text still counts its
      length against the 20 MB budget. CRLF text keeps its size. The
      step builds `version_compare_files` again with the wider check and
      makes its two triggers again; stored rows stay as they are.
47. The PR's own change after a new base (schema step 47;
    founder decision 2026-10-27).
    - Only for a file the PR changed (`from_base` 0) of a `new_base`
      compare: `own_additions` and `own_deletions` are the newer head
      against its merge base, `was_additions` and `was_deletions` the
      older head against its own; all four or none. Never with the
      counts between the heads (`additions`), never on a directory, never
      on a file only the base changed or one not checked. A file GitHub
      gives no count for (no patch and 0/0) is `no_count` `not_given`.
      The schema and the triggers refuse other rows.
    - Written with the compare, in its one transaction: GitHub's compare
      of each version's merge base and its head (page 1, renames
      included) lists each version's own change with its counts.
      Entries pair by path or rename (b's `new.rs` from `old.rs` with a's
      `old.rs`; `old.rs` renamed differently in each); a pair across two
      paths keeps the older path in `previous_path`. A path is the PR's
      when the two own changes to it differ, also when both heads hold
      the same file (status `unchanged`, only after a whole walk; else
      "not known"). When no patch tells (a binary, a diff too large) and
      the blobs differ, `from_base` is NULL (not known), with GitHub's
      counts. A walked path both versions change the same way is the
      base's (`from_base` 1). A list of 300 files may be cut:
      `own_complete` 0, the compare is not `complete`, a path the list
      may leave out has no count, and no total is shown. No blob is read
      for a count.
    - The patch of patches the line diff shows (`xray::interdiff`) is not
      stored; it diffs GitHub's two patches, and its sizes are these
      counts.
48. A path (schema step 48).
    - One read of a path's facts is one transaction: the repo, its
      facts and the path's kind. Facts read before the stored ones change
      nothing. A new default branch (or none) drops the merged PRs and the
      window of the old one.
    - Merged PRs come from GitHub's search, in slices of merge times:
      what is newer than the window oldest first, so that each slice
      meets it, then the rest newest first. A slice is stored only when every page of it was
      read, in one transaction with the window: a failure keeps what
      came before and stores nothing of its slice. Base drift (rule 72)
      stores slices for a repo with no path facts: its read found the
      default branch, and rows of another branch go in the same
      transaction. A range of more than
      4 pages is read in even slices of about 3; one read takes at most
      20 pages. After a read that ended early the window's end can be
      before its `fetched_at_ms`: the newest merges are then not known,
      and the path says `partial`. The window grows only by a slice that meets it;
      otherwise the newer window stays. A PR read before its stored row
      changes nothing; a slice of another branch than the stored facts'
      is dropped. A new read starts an hour before the window's end:
      search can list a fresh merge a few minutes late.
    - A merged PR's file list holds its first 100 files (`listed`
      fewer than `total`: cut). A cut list that does not name a path may
      still have touched it: it is counted as such, never as "not on it".
    - The open PRs section reads the open PRs' file lists of rule 37.
      Merge commits join the landed feed (`landed_commits.oid`) for CI on
      the branch, reverts and release; a merge commit the feed does not
      hold is "not known".
    - The daily prune drops facts older than 30 days and, with them, the
      window and merged PRs (a repo with a PR's base drift keeps them); merged PRs older than 90 days go, and a
      window starts at that age at most. A repo with stored facts stays.
      Rows it deletes count, so the WAL is emptied after: pruned titles,
      paths and CODEOWNERS text leave the file.
    - A read runs the newer gap first. When a newer slice did not meet
      the stored window and replaced it, the read takes the window as
      stored now and reads its old part again; it says it is complete only
      when the stored window covers what was asked.
    - A path's kind has its own read time (`path_kinds.fetched_at_ms`).
      Owners need it: only a path read as a file gets a rule.
49. A landed PR's author kind (schema step 49).
    `landed_commits.pr_author_kind` is the kind of account GitHub gave
    the merged PR's author, as rule 45 reads it: `user` or `bot`. It is
    stored with `pr_author` (rule 38); the schema refuses a kind without
    an author. NULL: not known, also for every row stored before this
    step. Landed's Bots tab reads it; a row with no stored title takes
    the kind of the cached PR's author.
50. Check history (schema step 50; founder 2026-11-01).
    - Each PR detail write stores its finished check runs: a run with a
      conclusion, a start and an end no earlier than its start, for a
      known head. A status has no run to time. A run read again replaces
      its row (keyed on `run:<database ID>`) when a column differs; one
      that ended more than 30 days before is not stored. An older
      fetch adds too: a finished run does not change. In the detail's
      transaction.
    - The same write removes the rows of every repo that ended more
      than 30 days before it.
    - A check's median (`PrDetailView::check_medians`) is over its repo's
      runs of the same name and workflow that ended `SUCCESS` on another
      head in the 30 days before the detail's fetch. Under 3 runs: no
      median ("median not known"), never a guess. A failed run's time
      would pull the median down, so it does not count.
51. When my review was asked (schema step 51; founder
    2026-11-01: WAITING ON ME shows how long it waited).
    - After a sync of the review-requested search, its open rows that
      are due are read, most recently updated first, 25 per query, at
      most 60: never read, updated since the read (`asked_updated_ms`
      is not `updated_at_ms`), read more than an hour ago (GitHub may not
      count a new request as an update), or read after now (a backward
      clock step). Other sections read none. The query holds each PR's
      open requests and its newest 50 request events; in the list query
      they made a page of 25 PRs about 1.5 s slower (cli/cli,
      2026-11-01), so they come apart.
    - `asked_at_ms` (`next::asked_at`, for the cache's owner): my newest
      request event when a request to me is open. Else, with the teams I
      am in (read once per read of the requests, 1 point; up to
      20 organizations of 100 teams each), the earliest of the newest
      events of the open requests to my teams. Without them (a cut list,
      a hidden organization, a failed read), the newest event of the one
      team request open that the token can see (the search matched me,
      so I am in it). NULL: no open request names me or a team of mine,
      several teams and mine not known, a cut open list, or no event for
      me among those read. A read older than the stored
      one changes nothing; each chunk is one transaction.
    - A row shows `asked_at_ms` only while `asked_updated_ms` is its
      `updated_at_ms`. A failed read keeps what is stored and logs;
      `sync_state.asks_error` keeps why until a read works, and `:next`
      says it ("review request times not read: …"). The row then shows
      no wait, never an old one. A rate limit or a refused token stops
      the sync, as after the other reads; another failure does not. A
      batch GitHub stops for asking too much is read in halves; one PR
      that still does stays due.
52. A PR's life (schema step 52; founder 2026-11-02:
    the life line under the PR view's facts, bots' reviews too).
    - The detail read asks `mergedAt`, `closedAt` and the PR's first 50
      reviews, oldest first, with their total (`reviews(first: 50)`;
      the other review reads hold the newest 100 or each reviewer's
      latest, so they cannot give the first one). `pr_detail_state.life_json` holds
      them: `{ "merged", "closed", "total", "reviews": [...] }`, each
      review as in `reviews_json`. The schema rejects a total under the
      reviews held.
    - `life::first_reviews` (core) finds the first review that is not
      pending by a person who is not the PR's author (it
      compares the review's login with the PR author's, from the same
      host; a bot's review is a note). `journey::of` makes the PR
      view's Journey line from it (it replaced the life line).
      NULL (a detail stored before step 52) is "not read yet" until the
      next detail read.
    - The journey's facts are in `life_json.journey` (rule 71).
53. What changed since my latest review (schema step 53;
    founder 2026-11-02: commits and force pushes since, and dismissals).
    - After a sync of the review-requested or the reviewed-by-me search
      (PRs I reviewed or commented on; a PR with no
      review of mine is never due),
      its open rows whose head is not the commit of my latest review are
      read when due: never read, or read for another head, review or
      update, or read after now (a backward clock step). Most recently
      updated first, 25 per query (1 point), at most 60 a sync.
    - The query asks `viewerLatestReview` (a pending review is none: the
      PR is left out), the last 100 commits, the newest 50 force pushes
      and the newest 10 dismissals. `commits`: the commits after the
      reviewed one, when it is among the 100; NULL when not (a force
      push rewrote it: on the founder's account, 8 of 8 such PRs had
      one since). `forced`: force pushes after my review; `forced_more`:
      GitHub holds older ones and all 50 read are after it. A head that
      is the reviewed commit stores 0 and 0.
    - `dismissed_from`, `dismissed_by_push`: from the dismissal event of
      my latest review, matched by the review's ID (`previousReviewState`;
      a `pullRequestCommit` says a push dismissed it). NULL when that
      event was not among the 10 read.
    - A row shows the read only while its head, my review's commit and
      its `updated_at_ms` are the stored ones: a new push or a new
      activity shows nothing until the next read, never an old count.
      An older read never replaces a newer one; each chunk is one
      transaction.
    - A failed read keeps what is stored and logs; `sync_state.since_error`
      keeps why until a read works, and `:next` says it ("changes since
      your reviews not read: …"). A rate limit or a refused token stops
      the sync. A batch GitHub stops for asking too much is read in
      halves.
54. The issues a `:next` row closes, and the open PRs that close each
    (schema step 54; founder 2026-11-02: duplicates).
    - After a sync of any of `:next`'s three searches, its open rows are
      read when due: never read, read for another update, read more than
      30 minutes ago (another PR can link the issue with no change to
      this one), or read after now (a backward clock step). Most recently
      updated first, 25 per query (1 point on cli/cli), at most 60 a
      sync.
    - The query asks each PR's first 3 `closingIssuesReferences` and each
      issue's first 10 `closedByPullRequestsReferences(includeClosedPrs:
      false)`. Live on cli/cli (2026-11-02), that list still holds merged
      PRs and its `totalCount` counts them: only `OPEN` PRs are kept, and
      `more` says that GitHub holds more than were read: past the page, or
      a `null` node, which GitHub hides from the token.
    - The checks of the PRs in a group (two open PRs or more on one issue)
      come from a second query by node ID, 50 per query: with every
      linking PR's checks the first query cost 9 points, not 1. The other
      PRs store no CI (not known).
    - A row shows the read only while its `updated_at_ms` is the stored
      one. An older read never replaces a newer one; each chunk, with its
      checks, is one transaction. A PR the host does not return stays
      due.
    - A failed read keeps what is stored and logs; `sync_state.links_error`
      keeps why until a read works, and `:next` says it ("PRs that close
      the same issue not read: …"). A rate limit or a refused token stops
      the sync. A batch GitHub stops for asking too much is read in
      halves.
55. A commit's patches (schema step 55; founder 2026-11-02:
    commit steps, kept in the cache).
    - GitHub's answer for one commit (`/commits/{oid}`) holds each file's
      patch; it is kept in `commit_files.patch` with the commit's file
      list. A commit never changes once made, so a kept patch is never
      stale; it goes with the list (the prune of commit files).
    - `commit_file_lists.patches` says the list was read with them. A
      list stored before keeps 0 and is read again when a commit step
      needs it; such a read replaces the list even when it is whole. A
      trigger refuses a patch in a list without patches.
    - The x-ray tree's read leaves the text out (`CommitFiles::patches`
      is false there); `commit_patches` reads one commit with it.
    - `Command::CommitDiff` reads the PR's commits (again when there is
      no list, or it is for another head), then the commit's files with
      patches from the cache or else the host (user lane), and builds its
      rows as the PR's diff does. A merge commit is not read: its step
      says why.
56. A landed PR's size (schema step 56; founder report 2026-11-05: "on
    Landed I only see `?`").
    - Before this step, a landed row took its size only from the PR
      list's cache (`pull_requests`, for the PR's head). That cache holds
      the PRs of my sections. Most landed PRs are not there.
    - The landed sync now reads the size of each merged PR by number
      (`Provider::merged_pr_sizes`), after the landings: new landings
      first, then stored rows with no read, at most
      `landed::SIZES_PER_SYNC` (100) per repo and sync. That is 2 queries
      of 50, 1 point each. A merged PR's size does not change, so it is
      read once.
    - The size goes on each commit of the PR (a rebase merge lands many).
      `pr_size_at_ms` says it was read. Counts NULL with it: GitHub gave
      none, or the PR is not merged; the row then says `?` and is not
      read again. The schema refuses counts without a read time, and a
      read time without a PR.
    - A commit stored again with the same PR keeps its size; with another
      PR, it loses it and is read again.
    - The landed read takes this size first, else the cached PR's size at
      its head.
    - A failed size read keeps the landings and logs; the next sync asks
      again. A rate limit or a refused token stops the sync, as the other
      landed reads do. A batch with a number GitHub cannot find
      (`NOT_FOUND`) is read in halves.
57. The PR of a push (schema step 57; founder report 2026-11-06:
    "Activity rows still show `?`").
    - Before this step, an activity row took its PR and size only from
      the PR list's cache. That cache holds the PRs of my sections, so
      most pushes had no size.
    - The events sync reads the PR of each push to a branch
      (`Provider::push_prs`), with the PR's head and size at that read.
      First by the branch's own PRs (rule 67). Then, only for the pushes
      that rule links to no PR, by the pushed commit: the one PR from
      the pushed branch in this repo that holds it. These reads run after every repo of the sync has
      its new events and landings, before older events: a slow read does
      not hold up the next repo's new events. The feeds are told after
      each repo whose reads changed a row. A push to the default branch,
      a tag, a landing and a push to a merge queue's ref
      (`refs/heads/gh-readonly-queue/`) are not read: the landed sync
      gives a landing's PR, and the merge queue's refs have no PR of
      their own. At most `events::PUSHES_PER_SYNC` (100) pushes per repo
      and sync, from the last 30 days: those never read first, newest
      first; then those read again, oldest read first. That is 2 batches
      of 50: per batch one branch query (6 points for 50 branches) and
      one commit query (1 point) for the pushes the branches do not link.
    - A repo's read starts no new query after `events::PUSH_PRS_FOR`
      (10 s) in one sync, but always sends its first. The
      pushes it did not reach get no row: the next sync reads them
      first, with no hold and no strike. Until then the feeds show their
      PR as not known. On oven-sh/bun GitHub took about 0.4 s per
      pushed commit: 100 pushes took 51 to 72 s in every sync.
    - A query that GitHub stops as too slow (a 502 or 504 after about
      10 s) makes that repo's later queries half its size. The GitHub
      provider keeps the size while Git Console runs, so the next sync does not
      send the query again. On bun a query of 50 timed out in
      every sync; 10 took about 5 s.
    - A push read with its PR is not read again: an open PR's size
      changes with each push, and each new push is a new event.
    - Pushes read with no PR are read again together, once an hour per
      repo, while they are younger than a day: a PR is often opened after
      its first push. When the oldest such read is an hour old, all of
      them are read together (1 point per 50). A repo with such pushes
      costs at most that once an hour.
    - The first read that finds a PR on a branch marks the earlier
      pushes on that branch, in the last 30 days, as due (`due`) when
      their read found no PR or failed, also after the third failure:
      the new PR is new evidence. Their strikes and holds go (a push
      never read well loses its row, and is read as new). They are read again at
      the next sync, also when they are older than a day. Git Console does not
      guess their size.
    - A failed read stores no PR. Strikes and holds:
      - A strike is a push's own failure: it failed alone, in a query of
        its own, for a reason the same query meets again (a GraphQL
        error, a timeout, a bad answer, an OID that is no commit). It
        adds 1 to `failures`: the push is read again an hour after the
        first strike, 6 hours after the second, and never after the
        third.
      - A hold is no fault of the push: its query failed with other
        pushes in it, or the read gave up before it. It sets
        `held_until_ms` to an hour from now (`events::HELD_FOR`), or
        keeps a later one, and leaves `failures` and `failed_at_ms` as
        they are: it never adds a strike or restarts a strike's wait. A
        push is due only when both have passed: its strikes' wait and its
        hold. An outage over many syncs leaves every push due again an
        hour later. A held push that then fails alone has 1 strike. A
        good read clears the strikes and the hold.
      - One bad push does not hold the others: a batch that fails is
        read in halves, down to one push, at most 8 failed queries per
        read, and at most 3 that GitHub stopped as too slow (about 10 s
        each). The read gives up then, and holds the rest.
      - A network failure or an HTTP 5xx, which the client already sent
        3 times, is the host's, not the batch's: it is not halved. It
        holds the rest of the repo's pushes and ends the push reads of
        the sync; the sync goes on with older events, and fails no
        repo. Other repos' pushes stay due for the next sync. GitHub's
        own timeout (`TIMED_OUT`, a 502 or 504 after 10 s) is not one:
        it is halved.
      - A repo the host no longer shows holds its pushes. A rate limit or
        a refused token holds nothing and stops the sync. What was read
        stays on every failure.
    - A read counts as written, and tells the feeds, only when it changes
      the PR, the head or the size of the push. The same answer again
      tells no one.
    - A row's size, in this order: a landing's merged PR size (rule 56); the PR
      list's cache at the event's head; a read of the PR at the event's head,
      by any push of the PR. Else a push that is no landing takes the newest
      size read after Git Console stored the push, by this table or the PR
      list, and says it is later (`FeedRow::pr_size_later`). "After" compares
      Git Console's own times: GitHub's event time is on another clock. Else
      not known.
    - A row's PR title (`FeedRow::pr_title`), in the feed's
      read transaction: a landing's is the title the landed sync stored
      with it, as the PR was merged (a title edited just before a squash
      merge is newer than the PR list's read); any other row's is the PR
      list's stored title. Else not known: the events sync reads no
      titles. The agent's event page reads none. By PR takes a merge's
      title for the PR when one has it.
    - Whether a row is on its repo's default branch (`FeedRow::on_default`): its ref is `landed_sync.branch`. Not known
      before the landed sync named the branch: `false`.
    - Whether a row's PR is stored as merged (`FeedRow::pr_merged`), read with its title: `pull_requests.state`
      is `merged`, or `merged_prs` holds it. By PR counts a push of the
      PR to the default branch that the landed sync has not mapped yet
      as its merge only then: an open PR's commit pushed to main is no
      merge.
    - Whether a linked push is to its PR's own head branch (`FeedRow::pr_branch`): yes when the PR read of its branch or the
      branch itself linked it, or a stored head or commit of a PR whose
      stored `head_ref` is the pushed branch. A landing, or a push of a
      PR's commit to another branch, is not. Not stored: read with the
      link.
    - GitHub's size is a three-dot diff from the base. At one head it
      stays while the base branch moves on, but it changes when the PR
      gets another base (a stack's parent is squash-merged and the child
      moves to main). A read at a push's head gives the size under the
      base the PR had then.
    - A row's PR: a landing's PR; else the PR this table read for the
      push; else the one cached PR whose head or commits hold the commit;
      else the PR of its branch (rule 60).
58. A PR's body in its own table (schema step 58; PR #429 follow-up).
    - Before this step, `body` was the 6th column of `pull_requests`.
      SQLite walks a row's overflow pages to reach a column after a big
      value, also when the query does not take that value. Agent PRs have
      bodies of 10 to 60 KB. The list read of 1,000 PRs took 11.35 ms
      with 30 KB bodies and 3.57 ms with empty ones, with the same
      columns. Now it takes 2.8 ms on a new cache and about 4 ms on an
      upgraded one: `DROP COLUMN` leaves the moved rows on sparse pages.
      Git Console does not VACUUM to pack them: that renumbers `landed_commits`
      rowids, which `landed_fts` keys on.
    - The body is in `pr_bodies`, one row per PR with a body. No row: the
      body is empty (`CHECK (body <> '')`). Not a column at the end of
      the PR row: a later `ADD COLUMN` comes after it again, and an update
      of the PR's facts rewrites the row with its body.
    - A new title writes the body's search terms again. When the body
      changes too, its row is deleted before the title changes and
      inserted after, in the same transaction, so the old terms
      are not written one more time.
    - A PR write that changes the PR's fields (newer `updatedAt`, or the
      same with a later fetch start) writes its body in the same
      transaction: an upsert that writes only a changed body, or a delete
      for an empty one. Writes of facts only (details, CI, size, stack,
      mergeable, read state) do not touch the body.
    - The PR view and search take the body (`COLUMNS`). The lists,
      `:next`, the overlap map and `doctor --verify`'s sample take no
      column and no page of `pr_bodies` (`LIST_COLUMNS`).
    - `pr_fts` and `pr_trigram` read title and body through the view
      `pr_text`. Triggers on both tables keep them: on a PR's insert, a
      title change and a delete, and on a body's insert, change and
      delete. The PR's delete takes its terms out before the delete
      (`pr_bd`): the cascade removes the body before an AFTER trigger
      runs, and the body's own trigger then finds no PR.
    - The step moves each non-empty body, drops the column
      (`ALTER TABLE DROP COLUMN`) and builds both indexes again from the
      rows. A prune removes a PR's body by the cascade, also when its
      repo goes.
    - The step blocks the first start after the update once, before the
      first frame: 1.7 s for 1,000 PRs of 30 KB. The log says when an
      upgrade starts and how long it took.
    - The step is one transaction, so the WAL grows by about the copied
      bodies plus both rebuilt indexes. On a full disk it rolls back,
      and the next start tries it again.
59. Releases placed again (schema step 59; founder report 2026-11-06).
    Before this step, a release whose merge base was off the first-parent
    chain was stored as holding no chain commit (`base_seq` 0). The step
    sets those to NULL (not known), and the next read of releases places
    each again (rule 20). It changes no other placement.
60. A push's PR by its branch (schema step 60).
    - A force push rewrites the commits a PR held, so no stored head or
      commit links it. The feed read (`link_by_branch`, in its read
      transaction) then links the push by its branch name. That name is
      the only link, and a wrong link is worse than none. The rule:
      only a `push` or `force_push` to a branch that no commit links; never a landing (an event the landed sync mapped, in any state), the repo's default branch, or a branch of a repo whose default branch is not known; only a cached PR of the same repo whose head branch is in that repo and has that exact name; only a PR open on the branch at the push: opened at or before it, and open when read at or after the push, or merged or closed at or after it; only when exactly one PR fits and no other may (an open PR read before the push, or a merged or closed PR updated at or after the push whose end time is not known). Else `null`.
    - Times are GitHub's: the event's `occurred_at_ms`, the PR's
      `created_at_ms` and `updated_at_ms`, and its end from
      `merged_prs.merged_at_ms` or else the detail's `life_json` `closed`
      (GitHub sets `closedAt` at a merge too). `updatedAt` is never
      before the end: a PR updated before the push ended before it.
      The stored state changes only when a read upserts the PR: a row
      read open before the push can have ended since, so it blocks the
      link and is never chosen.
    - The default branch is `landed_sync.branch`.
    - Step 60 adds `pr_head_ref` on `pull_requests (repo_db_id,
      head_ref) WHERE head_ref IS NOT NULL`. Without it each branch read
      every PR of its repo: 5,000 PRs and 500 branches took about 1 s.
61. The CI state of a detail's checks (schema step 61).
    - `pr_detail_state.ci_state` is the row's CI state when the detail's
      checks were stored, `''` for none. Kept checks keep theirs.
      A detail stored before the step holds NULL: not known.
    - Each sync sets the row's `ci_at_ms` to its start, also when the
      state did not change. The preview named a detail's checks only when
      they were at least as new as that time, so 30 s after a prefetch the
      next sync hid them. It now names them while the row shows the state
      they were read with; a NULL state keeps the time rule.
    - Prefetch reads a detail again when its head or state differs from
      the row's: a finished check does not move `updatedAt`. The read
      stores the row's state again. An active selected preview also ages
      out as described under Background detail batches.
62. The `[changes] repos` GitHub did not find (schema step 62).
    - The world sync looks up each `[changes] repos` name that no stored
      repo has. A name GitHub answers "not found" for (also a repo this
      token cannot see: GitHub gives both as 404) gets a row in
      `config_repos_not_found` with the time the lookup started.
    - One world sync's lookups are one transaction
      (`Cache::record_config_lookups`): a name found, by the lookup or as
      a stored repo, loses its row, and so does a name the config no
      longer lists. A lookup that failed another way (network, a 5xx)
      keeps what is stored. A run that stops on a rate limit or a refused
      token stores nothing. An older check never replaces a newer one,
      within the clock-step rule.
    - `activity` and `landed` read the rows in every run, also without
      `--sync`: a `--repo` the config lists and GitHub did not find says
      so, with the time, never "not synced yet" (`meta.
      repo_not_found_at_ms`). Before the step, only the run that synced
      knew it. The read leaves out a row whose name finds a stored repo
      now (another read stored it since): that row is old news until
      the next world sync removes it. A stored answer can be old, so
      the note ends with "then run again with --sync".
63. Landings with no PR mapped again (schema step 63). Before
    the step a stacked PR's landing was stored as `none`. The step
    deletes the `done` mark of each event with a `none` commit, so the
    next landed sync maps it again (a walk from the tip, once) and links
    the PR by its merge commit. Its rows stay until then.
64. Re-runs, commits inside a push, cancelled helpers (schema step 64; astral-sh/uv, 2026-11-10).
    - `workflow_runs.earlier_read` is the attempt whose earlier attempt
      Git Console knows the end of: it stored the attempt just before (not after
      a skipped attempt), or read it once
      (`actions/runs/{id}/attempts/{n-1}`, about 19 KB). Each landed sync
      reads at most 20 a repo, newest first: runs in reach that passed at
      an attempt above 1. A failed one sets `failed_attempt`, so the
      landing says "passed on retry" (uv f4dc197fe). An attempt GitHub no
      longer has (404) counts as read, with nothing failed. A failed read
      leaves the rest for the next sync.
    - `workflow_runs.jobs` is the job count of the stored attempt, of a
      run whose failed jobs are stored (rule 89) and of a
      cancelled run, read once (`attempts/{n}/jobs?per_page=1`, about
      2 KB), at most 20 a repo a sync. A run GitHub deleted (404) keeps
      NULL, and the runs after it are still read; `jobs_gone_attempt`
      (rule 113) stops the next asks. A new attempt sets it
      to NULL. A
      run with no job (a newer push cancelled a helper workflow before it
      started) is no run: GitHub's rollup lists no check for it (uv
      6d9249ab6: SUCCESS). It is left out of the row's CI, the window's
      counts and CI time, and the landing's runs. A run cancelled with
      jobs stays, and the row names the cancelled workflows.
    - GitHub runs push workflows only on a push's newest commit. A commit
      inside a push or a rebase merge (position above 0) with no run of
      its own takes the CI of its event's tip (position 0): its state,
      failed workflows, time and retries. The row names the tip
      (`ci_on`); the red line stays on the tip's row. The window's
      "failed CI" count follows the same rule. A merge-queue merge's
      commits keep their own runs (uv 588a741).
65. Every check counts in a landing's CI (schema step 65;
    oven-sh/bun, astral-sh/ruff, astral-sh/uv, 2026-11-11). The runs
    list holds push and merge-queue workflows only; a Buildkite status
    (bun 750f232af) or a CodSpeed check (ruff b9959a1) is only in
    GitHub's rollup.
    - `landed_commits.rollup_state` is `statusCheckRollup { state }`
      asked alone (the merge box's answer: the newest run of each check),
      verbatim; NULL with `rollup_read_ms` set: no check and no status.
      `rollup_read_ms` is the start of the sync that read it. The state
      is read also while the GraphQL budget is low; the names of
      the failed checks then wait for a later sync.
    - A landed sync reads the state of 100 commits for 1 point, at most
      300 a repo: new landings, then landings whose stored runs changed
      in this sync (so the rollup agrees with the runs read with it),
      then the due ones, newest first. Due: never read; landed less than
      `ROLLUP_SETTLE` (1 h) ago, as rule 66 says; a state
      that is not `SUCCESS` and not "no checks", or one read in the first
      hour, again after `RERUN_EVERY` (15 min) or a quarter of its age at
      the last read, if longer (a red landing 8 days old: every 2 days).
      After that hour a pass and "no checks" are final.
    - `rollup_failed` lists the failed checks that the runs do not name,
      as `[{name, failed}]`: check runs of other apps (by app), Actions
      runs of other events (by workflow), commit statuses (by context);
      the newest run of each check; `FAILURE`, `TIMED_OUT`,
      `STARTUP_FAILURE`, `ACTION_REQUIRED` and `CANCELLED` fail, as in
      the rollup. Read with every read of a failing state, at most 20
      commits a repo a sync (5 per point, up to 5 pages of 100 contexts
      each): a check can fail later under the same state. A new state
      sets it to NULL. A read that says the commit still fails but brings
      no names (past the cap, the read of the checks failed, or a next
      page of it) changes nothing on a row whose names hold a failure
      (`failed` over 0): its state, names and `rollup_read_ms` stay
      together as the older read gave them, and the rollup is due again
      in the next sync. So the names can be older than the last sync; no
      view shows how old they are. Before, each such read dropped them,
      and a red landing read "not known" until a read of its checks
      worked. A list of cancelled checks alone is dropped as before: it
      says "no failure", and another check can have failed since.
    - A row's CI (`landed::ci_with`, also for the window's count; and
      `failed_ci` in SQL for a read without the window's facts): a failing rollup is a failure, unless a cancelled
      newest Actions run alone explains it (it stays "cancelled"); a pending one is running; a pass needs a read: a rollup
      not read yet and Actions passed is "not known". A commit inside a
      push with no run and no check of its own takes its tip's rollup
      with its runs. `C`'s runs view and the preview show the tip's
      runs too (rule 66).
    - A failed or partial read stores nothing for the commits it did not
      answer; they stay as stored and wait for the next sync.
66. Gaps left after counting every check (schema step 66;
    astral-sh/uv, oven-sh/bun, 2026-11-11).
    - `rollup_failed_push` lists the failed push and merge-queue
      workflows of a failing rollup, as `rollup_failed` does the others
      (by workflow, the newest run of each check), read with it. A row
      with no stored run (older than the runs list's reach; uv eecb251e)
      shows them in `failed_checks` after the others, as the runs would
      name them; a row with runs ignores them. They name a failure and
      never change a row's CI. A `rollup_failed` stored before the step
      has no `rollup_failed_push`: the commit's names are read again
      once (`checks_due`), and the stored names stay until then.
    - `rollup_missing_ms` is when GitHub last answered `null` for
      `object(oid:)`: the repo has no such commit (no error comes with
      it). Only while no rollup is read; a later answer clears it. Such
      a commit stays "not known" and is due again after `RERUN_EVERY`
      or a quarter of its age at that answer, if longer, not in every
      sync; in its first hour, every sync. A rollup read in the landing's
      first hour is due again in every sync while it is `PENDING` or
      `EXPECTED`, else after a quarter of the landing's age at the read. A run of it read in a sync
      still asks for it at once.
    - "Red since" for a check the runs do not hold (Buildkite,
      CodSpeed): on the tip's own row, each name of `failed_checks`
      that no red workflow names gets a red streak from the stored
      rollups on the chain. A `SUCCESS` rollup is green for every check;
      a failing one with names read is red for the names it lists; any
      other commit (not read, running, no checks, names not read, or
      failing only in other checks) is no result. The streak, its
      changes and "no green run stored since" (from the oldest rollup
      read) follow the workflow rule (rule 46), so the `:ci` board, the
      badge and the red line say since when.
    - The preview of a landing reads its runs by the row's rule: a
      commit inside a push with no run and no check of its own shows its
      tip's runs, CI and failed checks, and names the tip (`ci_on`).
67. A push to a stacked branch (schema step 67; cli/cli,
    ratatui/ratatui, astral-sh/uv, 2026-11-11).
    - GitHub gives a commit on the default branch only the PR that
      brought it there. A stacked PR merged into the layer below, so its
      pushed commits name only that layer's PR (cli/cli `0f95a906`
      gives #14951, not #14952), and rule 57 found no PR from the
      branch. In 30 days that was 154 of 200 pushes to a branch on
      cli/cli, 29 of 44 on ratatui, 1,218 of 1,767 on uv.
    - For such a push, and for a commit GitHub does not know, the read
      asks for the branch's own PRs (`pullRequests(headRefName:)`, at
      most 10) with their head and their force pushes (at most 100
      each). A PR from the branch in this repo is the push's when
      GitHub recorded the pushed commit as a head of that PR: its head
      now, or the head a force push made. Else when a force push on the
      PR replaced the commit. Only when exactly one PR fits.
    - Why this rule, not time and not the newest PR: a branch name is
      reused (cli/cli `bagtoad/triage-ghmock-skill` has 4 PRs; uv's
      bots reuse one branch for over 100), and a PR is often opened
      after its first push, so a time window guesses. The pushed commit
      as the PR's own recorded head is GitHub's evidence. A closed PR's
      head can be the first commit a new PR from the same branch
      replaced (uv #22506 and #22511): a head the PR had wins over one
      it replaced.
    - None, as before: two PRs fit; the branch has more PRs than were
      read, or a PR more force pushes; a PR is hidden; no PR names the
      commit (a plain push inside a PR, later replaced; a push with no
      PR yet).
    - Measured on the pushes rule 57 left with no PR: the rule linked
      146 of 154 on cli/cli, 28 of 29 on ratatui and 951 of 1,218 on
      uv. On the 361 pushes where the commit gave one PR, it gave the
      same PR every time.
    - Cost: one more query per batch of pushes with a gap, one alias per
      branch: 6 points and 1.5 to 6 s for 50 branches, 1 point for 4.
      On uv about 40 pushes a day need it, on cli/cli about 5. It runs
      in the push reads, after every repo's new events and landings.
      A failure of this query fails its batch, as rule 57 says.
    - Step 67 marks each push read with no PR and no strike as due, so
      the next sync reads it again, within the 30 days.
    - The branch (founder decision 2026-11-12) is asked
      first for every push, and the commit (rule 57) only for the pushes
      this rule links to no PR. On oven-sh/bun the commit costs about
      0.45 s at GitHub, a branch about 0.07 s. In 30 days (2026-11-12)
      this rule linked 181 of 200 cli/cli pushes and 4,289 of 14,663 bun
      pushes: a plain push that a later push replaced is no head GitHub
      records. Where both rules give one PR they agree (35 on cli/cli,
      2,926 of 2,927 on bun). On the one other push the branch is right:
      bun `10835049` is the head of the closed #47517, pushed while it
      was open, and the commit named only the later #47554 from the same
      branch.
    - Live, side by side on fresh caches (2026-11-12, 9 syncs each): bun
      read 50 pushes per sync at 0.34 s each, against 0 to 50 (32 on
      average) at 0.46 s each before. GitHub stopped 1 query as too
      slow, against 2 before.
68. Who acted in an event (schema step 68).
    - The activity answer already holds each actor's account type
      (`actor.type`); Git Console reads it in the same request, no new call.
      `User` and `Mannequin` are `user`, `Bot` is `bot`, as rule 45
      reads GraphQL's `__typename`. No actor, or a type new to Git Console
      (`Organization`), is NULL: not known. Never read from the login.
    - Live on cli/cli (2026-11-12): the REST type and GraphQL's
      `__typename` agree for the same account (`databaseId`):
      `dependabot[bot]`, `github-actions[bot]` and `Copilot` are `Bot`
      (GraphQL logins `dependabot`, `github-actions`,
      `copilot-swe-agent`); `BagToad` and `williammartin` are `User`.
    - `events.actor_kind`: 'user' or 'bot', only with an `actor_login`
      (CHECK). An event is stored once and never written again, so an
      event stored before the step stays NULL: not known, never a
      person. The step changes no data.
69. "New since I last looked" in Landed (schema step 69).
    - New means mapped into the cache after my last look, not landed
      after it: a merge from days ago that Git Console maps only now is new.
      The event's `seq` does not apply: an event is stored before its
      commits are mapped, and a deep landing is mapped syncs later.
    - `landed_commits.mapped_seq` takes the next number of the `meta`
      counter `landed_seq`, which only grows, when Git Console first stores the
      commit. A commit mapped again (an upsert on the same repo and oid)
      keeps its number and stays seen, as an event stored again keeps
      its `seq`. A commit deleted and mapped again later gets a new one.
      The schema requires the number on insert, keeps it unique, and
      refuses a change.
    - Rows stored before the step take their rowid as their number, as
      events did in step 9, and the counter starts at the highest. No
      look at Landed was saved before the step, so every mark is above
      them: they are never new, and the first look after the upgrade
      counts them seen. Until then no repo has a mark, and nothing is new.
    - A repo's history resync gives the new rows numbers
      after the stored ones, in their old order, and renews `cache_id`:
      every look reads as lost once. A row it keeps (older than the new
      read) keeps its number.
    - The look is kept as activity's (rule 18), in its own file per
      account (`looked-landed/`, JSON): one mark per repo, the highest
      `mapped_seq` seen there and when. Leaving Landed moves the mark of
      each repo it showed, never past a new landing that `/`, a tab or
      the Health tab hid. Landed's marks never move activity's, nor the
      other way.
70. The base a detail saw (schema step 70).
    - GitHub's commit list of a PR follows its base, not only its head:
      j178/prek#3014 went from `main` to `hook-impl` with no push, and
      its list went from 11 commits to 10 under the same head.
    - `pr_detail_state.base_oid` is the detail's `baseRefOid`, as
      `head_oid` is its head. It is GitHub's base at the PR's last
      update, not the base branch's tip now: the commit list
      read (`pr_version_reads.base_oid`) gives the same field, so the two
      compare. A detail stored before the step holds NULL: not known.
    - A commit list whose head or base differs from the PR's
      (`CommitList::against`) is not the PR's now: the open x-ray reads it
      again after a detail names a new base, opening the x-ray reads it
      again, a commit step reads it again first, and the tree takes the
      list's own age and says "for an older base". `gic xray pr` gives
      `commits_current: false`. A base not known on one side (a list
      stored by an older build, a detail stored before the step) is judged
      by the head alone, as before.
    - Of two bases, the one read later is the PR's: a list read after the
      detail (its `fetched_at_ms` after the detail's) names the newer
      base. It is not read again; the tree says "for a newer base than
      the PR's detail" and takes the detail's age, the older of the two.
    - The step changes no data. The next detail read stores the base.
71. A PR's journey (schema step 71; doc 59;
    founder 2026-11-14).
    - The detail read also asks the PR's ready, draft, merge-queue and
      review-dismissed events (`timelineItems(first: 100)` of those five
      types, oldest
      first, with `filteredCount`: `totalCount` counts the whole
      timeline), its first 20 approving reviews with their total
      (`reviews(states: [APPROVED])`), and `mergedBy`. No new request:
      the read still costs 1 point (dry run and real), and its answer
      grows by 83 to 660 bytes (five public PRs, 2026-11-14).
    - `life_json.journey` holds them: `{ "draft", "total", "items":
      [{kind, at, reason}], "approvals_total", "approvals": [...],
      "merged_by": {login, kind} | null }`. `kind` is `ready`, `draft`,
      `queued`, `unqueued` or `dismissed`; `reason` is GitHub's removal
      reason, verbatim; a `dismissed` item has `previous` (the review's
      state before, verbatim) and `review` (`{author, kind, state, at}`
      as in `reviews_json`, or null). A push can dismiss an approval:
      GitHub then gives it the state `DISMISSED`, so the approvals read
      does not hold it, and only its dismissal event does (microsoft/vscode#348236;
      12 of about 160 merged PRs, 2026-11-14). `draft` is the PR's draft state in the same answer. A
      read whose event type or time Git Console cannot read fails, and nothing
      is stored. A detail stored before the step has no `journey`: not
      read yet, until the next detail read.
    - `journey::of` (core) makes the stages: opened, ready (the first
      "ready for review" of a PR opened as a draft: the first such event
      is "ready"), first review (rule 52), approved (the first approving
      review by a person who is not the author, a dismissed one too, by
      the same rule as the first review (`life::first_of`); a bot's
      earlier one is a note), queued (the last entry to the merge queue,
      with the first entry and the time in the queue over every entry; a
      removal with the reason `merged` is the queue merging the PR, not
      a removal),
      merged (and by whom, typed by `__typename`), CI on the default
      branch (when the last workflow run on the landed commit ended,
      rule 19) and the first release (rule 20). A stage the read does
      not hold whole (more events or approvals than read) is not known;
      no approving review is "none", never "not approved" (prow repos
      approve by labels).
    - A stage's wait counts from the nearest stage before it, in that
      order, with a time no later than its own. The release's counts
      from the merge only (DORA's lead time).
72. Base drift (schema step 72; doc 59;
    founder 2026-11-14).
    - One read: GitHub's REST compare of the base branch (by name) and
      the PR's head, from page 2 with one commit per page (the tip as
      `base_commit`, the merge base, `behind_by`; 7 to 23 KB, no GraphQL
      point), and the repo's default branch. A PR's `baseRefOid` is not
      the tip: it is the base at the PR's last update.
    - A good read replaces the stored facts unless those are from a
      later read (a clock step aside), and clears a failure stored
      before it. A failed compare stores its error code, start, head and
      base (step 73) and keeps the facts; a failure older than the facts
      is not shown, nor one for another head or base (after a push it
      neither shows nor holds the new head's read), nor one stored
      before step 73. A failed read of the merged PRs after a good
      compare is stored apart (`prs_error`): the commit facts stay
      fresh. A branch or head GitHub does not have is `not_found`.
    - Readers: the TUI's open PR view, and `pr status --sync`
      only in the shell. `:next`'s sync, writes and `ci rerun` read the
      PR without it.
    - Facts for another head or base than the PR row's are not shown:
      not read yet. Only an open PR has a drift.
    - Commits: when the landed sync walks the base (`landed_sync.branch`)
      and `main_chain` holds the merge base and the tip, the first-parent
      commits between them; the PRs that landed them from
      `landed_commits` (a commit with no landed row, or a link not known,
      makes them not known). Else GitHub's `behind_by`, which also counts
      each merged branch's commits (rust-lang/rust#161950: 197 against 6).
    - PRs: the merged PRs of rule 48 for the default branch only (a
      stacked base: not known), for a merge base at most 30 days before
      the read (else not known). The read fills the store from the merge
      base's commit time to the read, in the background, at most 20
      pages, only while the GraphQL budget allows background reads. A PR
      is since the merge base when its merge time is after the merge of
      the merge base's own PR (when stored), else after the merge base's
      commit time, and no later than the merge of the tip's own PR (when
      stored), else the read: bors and merge queues make a merge commit
      hours before it lands (rust-lang/rust 29a5d06: committed 11:25, its
      PR merged 14:31). When the window of rule 48 covers that range,
      the list is complete. Else the PRs the chain names are counted, and
      those not stored yet are "not checked yet"; with no chain, how many
      is not known.
    - A merged PR touches the PR when one of its listed files is one of
      the PR's files for its head (rule 37); with a cut list on either
      side and no shared file it may touch them, never "does not".
73. A failed base drift read keeps its head and base (schema step 73). See rule 72.
74. Issues (schema step 74, ADR 0034, `docs/specs/issues.md`).
    - `issues` holds one row per issue, keyed by `(repo_db_id, number)`.
      The node ID is unique among rows with no `moved_to` (a partial
      unique index): a transfer gives the issue a new repo and number,
      and the old row keeps its last data and gets `moved_to`, the new
      issue's stable ID. Git Console never merges two rows by guess.
    - `state` is `open` or `closed`; `state_reason` is GitHub's
      `stateReason` (`IssueStateReason`): `REOPENED` only on an open
      issue, `COMPLETED`, `NOT_PLANNED` or `DUPLICATE` only on a closed
      one. NULL with `state_reason_known` 1: GitHub gave none; with 0:
      GitHub gave a value Git Console does not know or one that does not fit the
      state, and a view says the reason is not known. A closed issue has
      a close time (GitHub gave one for each of 500 closed issues back
      to 2009, 2026-11-16); an open issue has no close time and no
      closer. `moved_to` never names the row itself, and a fix row
      cannot move beyond the count of its read.
    - Who wrote it: `author_login` (NULL: GitHub gave no account),
      `author_kind` (`user` or `bot` from `__typename`; NULL: not known)
      and `author_association`, verbatim.
    - `labels_json` and `assignees_json` are JSON arrays.
      `labels_total` and `assignees_total` are GitHub's counts and are
      never less than their lists; a list cut (labels at 100, assignees
      at 20) says so.
    - A part a read did not give is NULL, never 0 or "none":
      `comments_total`, `thumbs_up`, the sub-issue summary (`sub_total`,
      `sub_completed`, both or neither) and the dependency summary (the
      four `blocked_by_*` and `blocking_*` columns, all or none). A
      summary whose part GitHub counts above its total is not true: it
      is stored as not known, never cut to fit.
      `type_known` 0: the issue type was not read; 1 with no
      `type_name`: the issue has no type. `parent_json` and
      `duplicate_of_json`: NULL not read, JSON `null` none, else
      `{repo_db_id, full_name, number}`.
    - `closer_json`, for a closed issue only: how its last close event
      says it closed, `{kind, at, actor, reason}` with `kind` `pr` (and
      `pr`: `{repo_db_id, full_name, number}`), `commit` (and `oid`),
      `no_closer`, `project` or `unknown`. `no_closer`: the event names
      no closer, so no PR or commit that closed it is visible to the
      token (GitHub gives `null` when none did and when the token cannot
      see the one that did); `actor` closed it, and a view never says
      "closed by hand" from it. `unknown`: no close event in the answer,
      or an access error on it. A linked PR did not always close the
      issue: the closer is kept apart from the fixes.
    - `issue_fixes`: the PRs of `closedByPullRequestsReferences`, in
      GitHub's order, each with its state, draft flag, merge time and
      merge commit, review decision and CI rollup at the read (with
      `review_known` and `ci_known` as in rule 3). `fixes_total` is
      GitHub's count and `fixes_at_ms` the read's start; both NULL: not
      read. A trigger refuses a fix row with no read or at a place at or
      beyond the count. More PRs than rows: GitHub has more than Git Console
      read.
    - The body is in `issue_bodies` (no row: empty), and search reads
      title and body through `issue_text`, as for PRs (rule 58).
    - `issue_details`: the last detail read's start, GitHub's comment
      count, whether older comments were not read (`older`), and the
      timeline events (`timeline_json`: `{total, items}`, with `total`
      GitHub's count of the asked kinds, never less than the items).
      The timeline holds the newest 100 events of the read kinds, as the
      comments are the newest; `total` above the items: older events
      were not read. `issue_comments` belong to that read; a comment's
      `minimized_reason` is kept only on a hidden comment.
    - `issue_members(tab_key, issue_pk)`: which issues a tab shows now.
      A tab's sync state is the `sync_state` row `issues:<tab key>`.
    - Writes (`cache/issues.rs`). One read of a tab is one
      transaction: its issues, its members and the tab's
      `issues:<key>` sync row (rule 1). Members leave only after a
      complete read, by set difference (rule 6); the issue rows stay.
      A read that started before the tab's last stored read changes no
      membership and no freshness. A failed read stores its error and
      the next allowed try, and changes no row. A rate limit on a tab
      holds every tab and section of the account, and a section's
      holds the tabs (`world_hold` reads both).
    - An issue's row follows rule 3: an older `updatedAt` never
      overwrites newer facts, and on a tie the later-started read wins.
      Its closing PRs follow the same rule: an answer with an older
      `updatedAt` never writes them, though its read can start later (a
      late answer, a clock step). They change without
      moving the issue's `updatedAt` (CI, a merge), so among reads of one
      update the later-started read wins, and one read replaces them
      whole. A read that did not ask for them keeps them.
    - A transfer: a read that stores an issue whose node ID a live row
      of another repo and number holds marks that row `moved_to` (unless
      that row's `updatedAt` is newer). A detail read for a stored issue
      (by its node ID or by number) that the host answers with another
      issue marks the row asked for only when the answer names a
      transfer from that row's repo (`TransferredEvent.fromRepository`).
      Else the answer is its own row and the row asked for stays: a
      renamed or reused repo name gives an unrelated issue. The marked
      row keeps its last data, and no later write of its row clears
      `moved_to`: a late read of the old ref (the search index lags)
      changes the row's facts and leaves it moved.
    - A detail read replaces the stored comments and timeline whole,
      unless the stored detail is from a later read. Its row and closing
      PRs are stored as a list read stores them.
    - Retention: the daily prune deletes an issue in no tab that no read
      or open touched for 30 days, with its body, fixes, comments and
      search terms, as for PRs (rule 5); one the change log holds as
      followed stays. A repo with a stored issue stays, and one whose
      `triage_repos` row is at most 30 days old.
      Members of a tab that the config no longer has are not forgotten
      yet: the TUI's tabs come later.
    - `issue_triage`: the viewer's own decisions, by the issue's stable
      ID, so a pruned issue row does not lose them. At most one snooze
      (with its end) and one staged decision (with its writes, a
      non-empty JSON array) per issue; `seq` orders them for undo.
      Behaviour comes with the Triage tab.
75. When GitHub sent a review comment (schema step 75; founder
    2026-11-16, option A). `review_comments.published_at_ms` is GitHub's
    `publishedAt`: when the comment's review was sent, and others could
    first see it. `created_at_ms` is when the author drafted it in a
    pending review (cli/cli#14796: sent 6 minutes later; cli/cli#14475:
    4 h 43 min later). "New since you looked" (`review::is_new`,
    `thread_is_new`, `activity_since`, `new_replies_in`, `seen::news`,
    `seen::data_of`), the time a thread waits on me (`:next`) and the age
    a thread comment shows, and the order `pr threads --after` pages in,
    use the later of the two (`CommentRecord::sent_at_ms`). NULL: not
    sent (the viewer's pending review), or stored before this step;
    then `created_at_ms`, as before. The next detail read stores it. No
    CHECK orders the two times: GitHub's `publishedAt` can be earlier
    (rust-lang/rust#166005: 1 s; Project-Tick/MeshMC#9: comment written
    at 20:22:41, `publishedAt` 20:11:57, the review it joined). Records
    keep the stored value as GitHub gave it. Edited comments
    (`lastEditedAt`) are not stored.
76. A base change's branch names (schema step 76).
    - The commit list's first page asks each `BaseRefChangedEvent` (a
      base change by hand) for `previousRefName` and `currentRefName`,
      and asks for `AutomaticBaseChangeSucceededEvent` too: the base
      change GitHub makes itself when the base branch merges, with
      `oldBase` and `newBase`. No new request, no new point; the type
      is in the github.com, GHE.com and GHES 3.19 to 3.22 schemas. The
      names are stored as GitHub gives them, as host text, in
      `from_ref` and `to_ref`, and the second type as a `base_change`
      with `automatic` 1, with the rest of the version read, in its
      transaction and under its replace rules (rule 43). A name GitHub
      leaves out or gives empty is NULL: not known.
    - Only a `base_change` row has names or `automatic` 1 (CHECK). An
      event stored before the step has no names: not known, until the
      next read of the commits. Its `automatic` is 0: Git Console asked only
      for base changes by hand then.
    - Each event is what GitHub said, alone: never chain one event's
      `to_ref` to the next one's `from_ref`. j178/prek#3014 (live
      2026-11-17): `main` to `hook-impl` by hand, `hook-impl` to `main`
      automatically, `main` to `repo-url` by hand, `repo-url` to `main`
      automatically. Without the automatic events, the last row named
      `repo-url` while the base was `main`.
    - The x-ray draws each base change as one row, with the names it has
      and its age, and "automatically" for one GitHub made; it cleans
      the names first (`text::clean`).

78. The Triage tab (schema step 78, `docs/specs/issues.md`).
    - `triage_repos`: what the last triage read of a repo said: the
      viewer's `viewerPermission` verbatim (NULL: GitHub gave none),
      issues on, archived, `issueCreationPolicy` (NULL on a host
      without it), the first 100 label names with GitHub's count, and
      the enabled issue types (NULL on a host without them). A row is
      replaced only by a read that started later.
    - A repo's open issues are stored as an issue tab with the key
      `triage:<repo_db_id>` (rule 74): the issues and their membership
      in one transaction with the repo's sync state; a complete read
      prunes; a partial one prunes nothing (rule 87); a
      failed one stores the error and keeps every row. The tab's whole sync has
      its own row, `issues:triage`.
    - `issue_triage_facts`: one issue's who-spoke facts from the same
      transaction: the newest 10 comments without text (who, kind,
      association, when, hidden), GitHub's comment count, the text of
      the newest 3 (never more than the comments read), the newest 20
      events that can be a member's triage with GitHub's count, the
      pending suggestions (NULL on a host without them), what the
      viewer may do, and the lock. Facts of a read that started before
      the stored ones never replace them.
    - `issue_triage` (step 74) holds the viewer's staged decisions
      (`writes_json`: per write its own fields, and for an undo's writes
      `leaves`, what it does not take back, which an older Git Console does not
      read; the issue's `updatedAt` as the user saw it in `fingerprint`,
      `seq` for the order) and snoozes (`until_ms`, the issue's activity in
      `fingerprint`); `issue_triage_asked` when Git Console sent a "needs info"
      decision. All are keyed by the stable issue ID, so a decision outlives a
      prune of the row. Step 78 builds the table again with a third kind,
      `sending`: a send claims a staged decision before its
      first write (one `UPDATE` matched on `seq` and `decided_at_ms`, so of two
      Git Console windows on one cache only one gets it), deletes it when a
      write went out (or may have), and stages it again when none did. One left
      after a crash or a quit shows as "may have gone out"; no batch takes it,
      and only a new decision or a drop ends it.
    - The queue (`triage::judge`) is computed when it is read, from
      these rows, the config and the time: never stored.
79. An issue's links and its fixes' titles (schema step 79,
    `docs/specs/issues.md` "The issue view").
    - `issue_fixes.title`: the closing PR's title as the read gave it,
      host text. NULL: not read (a fix stored before step 79); the issue
      view then shows no title, never an empty one.
    - `issue_related`: what the last read of an issue's links named
      (`issue_records::read_related`, `Cache::record_issue_related`):
      its sub-issues and the issues that block it, each as GitHub's
      count and the issues read (`{total, items}`, items as
      `parent_json`). `blocked_json` NULL: not read (GitHub Enterprise
      Server has no issue dependencies). The issues themselves, and the
      parent, are rows of `issues`, written by `upsert_issue` with the
      read's start (a newer stored row stays). One read is one snapshot
      that replaces the stored one, unless that is from a later-started
      read. An issue the cache does not hold stores no links. The row's
      own summary (`sub_total`, `blocked_by_total`) decides whether the
      view shows the part; the links give its rows.
80. An issue's fields (schema step 80, `docs/specs/issues.md`
    "Issue types and fields").
    - `issues.fields_json`: the issue fields set on the issue as the row's
      read gave them, `{total, items}`: GitHub's count, and each value
      read as `{name, kind, values}` (`issues::IssueField`), host text. A
      CHECK refuses a list longer than its count. NULL: not read (GitHub
      Enterprise Server 3.19 and 3.20, or a server whose version Git Console
      cannot read, where the queries leave the fragment out, or a
      row stored before step 80): the views say "not known", never none.
      A read that did not ask for the fields (`fields: None`) stores NULL,
      not known: the stored value would show under the row's newer
      read time. An older build kept the stored value.
      `{"total": 0, "items": []}` is none set. It is a row column
      (`ROW_COLUMNS`), so it follows the row's update rule.
    - `issue_details.updated_ms`: the issue's `updatedAt` as the detail
      read saw it (host time). `:next`'s issue lane trusts the
      stored comments only when it is at or after the issue's stored
      `updated_at_ms`: a new comment moves `updatedAt`, so an older detail
      may miss it. Two host times, never Git Console's clock against GitHub's.
      NULL: stored before step 80; the comments then count as not known
      until the next detail read.
81. The issues a landed PR closes (schema step 81,
    `docs/specs/issues.md` "Issues per release").
    - `landed_pr_closes`: one row per landed PR (repo ID and number, the
      stable key), as the landed sync's read of its closing links gave
      them. `kind`: `read` (a merged PR's links), `not_merged` or `gone`
      (GitHub found no PR of that number): no links to read, so the PR
      leaves the due list and its links stay not known, never none.
      `updated_ms` is the PR's `updatedAt` the read saw (host time, > 0;
      NULL only for `gone`), `read_ms` when the read started (Git Console's
      clock, > 0), `issues_json` each issue as `["owner/name", number]`
      (host text, the host's order; `[]` unless `read`), `more` when the
      PR closes more issues than read (25 a PR) or an organization kept
      one from the token (0 unless `read`). CHECKs refuse a JSON value
      that is not an array, and a first element that is not a name and a
      positive number (a CHECK cannot read every element).
    - `landed_pr_closes_failed`: a read of the PR that failed for a reason
      the same query meets again (a malformed answer, an HTTP 4xx): its
      strikes and the last one's time. The PR is due again 1 hour after
      the first strike, 6 hours after the second, and never after the
      third (`events::FAILED_AGAIN`). A stored row ends its strikes.
    - A row counts for the PR only when no stored PR row is newer: its
      `updated_ms` is at or after `pull_requests.updated_at_ms`, or the
      cache holds no row of the PR. Else the PR is due again, and its
      links are not known; the row stays until the next read replaces it.
    - A read that started before the stored one replaces nothing, unless
      the stored one is from after a backward clock step. A failed or
      rate-limited read writes nothing, so "not read" never turns into
      "closes none". The rows are written in the landed sync's
      transaction.
    - The events prune drops the rows (both tables) of a PR no landed
      commit names.
82. The commits that left a PR at a base change (schema step 82).
    - GitHub lists the commits on the PR's head that are not on its base
      (`baseRefOid`). A base change with no push can make the list
      shorter under the same head (rule 43): j178/prek#3014
      went from 11 commits to 10 when its base changed from `main` to
      `hook-impl`, and 3c85595 left. The list is replaced on each read,
      so the commits that left are kept apart, per base change.
    - When a read of the commits replaces a stored one, in the same
      transaction, the commits of the stored list that the new list
      lacks are stored for the base change, in the order of the stored
      list, only when all of these hold: both lists are whole (`listed`
      equals `total`); both reads hold every timeline event GitHub
      counted; both are for the same head; the base commits differ; the
      only event the new read holds that the stored one did not is one
      base change (by GitHub's node ID); and the stored read was on the
      branch that change left and the new read on the branch it went to.
      A read row with no commits: none left.
    - The branches come from `baseRefName`, stored with each read in
      `pr_version_reads.base_ref` (host text, compared in Rust only), and
      from the event's `from_ref` and `to_ref` (rule 76; `oldBase` and
      `newBase` for one GitHub made, the same short names). Branch names,
      not times: GitHub's event time and Git Console's clock differ. Without the
      branch check, a list read just after the base change, on the new
      branch but before GitHub listed the event, would count the new
      branch's later commits as left with the change.
    - The commits that left are the difference between the two reads.
      A commit that the new base took in between the base change and
      the read after it counts as left too. It is in the new base, so
      the line stays true.
    - Else nothing is stored: not known, never none. That covers a base
      change before Git Console's first read (the list before is gone), a cut
      list or timeline, a push or a force push with the base change (a
      new head), two base changes or a base force push between the
      reads, a list read after the base change but before GitHub listed
      the event (the new branch), a read whose branch is not known, and
      a list stored before Git Console read versions.
    - Rows are keyed by the PR and the event's node ID, never by branch
      names. They are written once (`ON CONFLICT DO NOTHING`; triggers
      refuse every UPDATE): a later read, whole, cut or failed, never
      changes or removes them. They go when the PR goes.
    - The x-ray shows them under the base change (`docs/specs/cli.md`).
      A cache that upgrades to step 82 holds no rows: each base change
      stored before is not known. Its stored read has no branch either,
      so the first base change after the upgrade is not known; the next
      read stores the branch.
83. What a PR's words say about the account (schema step 83).
    - `pr_detail_state.asks_json`: `:next`'s rule (`next::asks`) over the
      stored comments and reviews' text, run for the cache's login when
      the detail is written, in the same statement as
      `conversation_json`. `{me, state}`, and with `state` `asked` also
      `first`, `newest` (host times of the first and the newest asking
      word) and `by` (`[{author, kind}]`, host text, at least one). `me`:
      the login the rule ran for; another login now (a renamed account)
      reads as not read. `state`: `asked`, `no`, or `cut` (a list GitHub
      cut holds no word of mine: a new read cannot tell more while it
      stays cut). CHECKs refuse an unknown state, a missing `me`, an
      `asked` without `first`, `newest` or a non-empty `by`, `first`
      after `newest`, and those fields on another state.
    - NULL: the reviews' text was not read (a read from an older build);
      `:next` reads the PR again.
    - `:next` reads only this column, never `conversation_json`: for 150
      PRs of 100 words each (about 6 MB), parsing the conversations took
      11.5 ms of the cache thread on each read; the digest takes about
      1 ms (release, 2026-11-18).
84. Two partial indexes for the landed window's counts (schema step 84). No new data: they change plans only.
    - `runs_failed ON workflow_runs (repo_db_id, head_sha) WHERE
      conclusion IN ('failure', 'timed_out', 'startup_failure')`: the
      window's failed count (`failed_ci`) looks up a commit's failed
      runs without reading the rows of the runs that passed.
    - `events_landings ON events (repo_db_id, git_ref, occurred_at_ms)
      WHERE kind IN ('push', 'pr_merge', 'merge_queue_merge',
      'force_push')`: the count of landing events not mapped yet reads
      only the default branch's landing events, not every event of the
      window.
    - SQLite uses a partial index only when the query's condition holds
      the index's condition word for word. `failed_ci` and
      `landed::LANDING_KINDS` keep the same words;
      `the_window_counts_use_their_partial_indexes` checks both plans,
      on a fresh cache and with a busy cache's statistics.
    - On the busy cache (`an_old_busy_cache_reads_fast`, 30 days), the
      failed count took 15 ms instead of 21 ms and the landing events
      6 ms instead of 12 ms; the file grew by 1 MB of 47 MB.
    - `CREATE INDEX IF NOT EXISTS`: a test that sets `user_version`
      back runs the step again.
85. A check run's app (schema step 85).
    - `pr_checks.app_id` and `check_history.app_id`: the database ID of
      the app that made a check run (`checkSuite { app { databaseId } }`
      in the detail's checks; the base's rollup reads the same field).
      The ID, not the name: an app's name and slug change when it is
      renamed. CHECKs refuse an ID of 0 or less, and one on a commit
      status.
    - NULL: a commit status, a check GitHub gave no app for (a private
      app: GraphQL answers `app: null` for grafana's own Semgrep app,
      REST names it), or a check stored before this step. Nothing marks
      the rows stored before: a NULL means "not known" in each case.
    - Two apps can report a check of one name. `ci failures` matches a
      failed job to the base tip and to the PR's older pushes by
      workflow, name and app (`origin::Key::same_job`, `origin::of_job`):
      a run of the same app counts when the commit has one; a run of
      another known app never counts; only when the commit has no run
      of the job's app, or the job has no app, do runs with no app count
      by name, as before (a private app's newer pass
      must not hide the same app's failure).
    - The PR view's newest run of a check (`core::checks::newest`, rule
      26) counts the app too: another app's newer pass no longer hides a
      failure. Within one read, no app (a private app) and an app are
      two apps; a detail stored before this step has no app for any
      check. The checks view's change marks (`changes::checks`) and its
      cursor take a check seen with no app as the same check when the
      next read brings its app, so the upgrade marks nothing.
    - A check's median (rule 50) groups another app's check by its app
      too, with no app as one more group. An Actions job is keyed by its
      workflow alone, so its runs stored before this step still count.
    - A required check (rule 27, `merge::waits`) counts the apps its
      rule takes. A rule with any source, or whose app Git Console did
      not read (branch protection), counts each app's run: a failure of
      either fails it; before this step, only the newer run counted. A
      rule bound to one app leaves out only another known app's run; a
      check with no app counts by name, as `same_job` matches.
    - The field costs no point: the detail read and the base tip read
      stay at 1 point (grafana#137900, cli/cli#14474, pytorch#196435,
      2026-11-19). `App.databaseId` is in every supported GHES schema
      (3.19 to 3.22).
    - Where a read asked GitHub's `isRequired` (rule 86), it decides a
      required check before the apps do.
86. GitHub's word that a check is required (schema step 86).
    - `pr_checks.is_required`: GitHub's `isRequired` of the check for
      its PR (`CheckRun` and `StatusContext` alike): 1 must pass before
      the PR can merge, 0 need not. A CHECK refuses any other value.
      It answers what the rules leave open: a commit status under a rule
      bound to an app (GitHub gives no app for a status), a private
      app's run (`app: null`), and branch protection, whose app Git Console
      does not read (rule 27).
    - NULL: not asked, or stored before this step. `isRequired` needs
      one PR (`pullRequestId` or `pullRequestNumber`); GitHub refuses
      it with no PR. The single detail read (by ID or by number) and
      every checks page ask it; the background batch of up to three PRs
      cannot, and switches it off (`@include(if: $required)`, false
      there). The base tip's rollup has no PR and never asks.
    - A read that did not ask never writes NULL over an answer: the
      detail write keeps the stored answer of the same `check_key` of
      the PR, but only while the PR's base branch
      (`pull_requests.base_ref`) and the base's rules (`merge_json`) are
      those of the new read. GitHub's answer depends
      on both: a stacked PR retargeted to `main` keeps its runs, and a
      kept "not required" would hide what `main` requires. With another
      base or other rules the check reads NULL, and the rules decide. A
      check that only a batch read saw stays NULL until a single read
      asks. A read that asked replaces the answer.
    - Use: rule 27 (`merge::required`, `BaseRules::requires`) and
      `ci <PR>`'s `required`. `:next` snoozes do not change: a row's
      fingerprint holds the head, the CI rollup state and the review,
      not the required checks.
    - Cost: no extra point (grafana#138305, 117 contexts: 1 → 1;
      junegunn/fzf#4722, 1 context: 1 → 1; 2026-11-19), and up to
      about 0.3 s more on 100 contexts. Every supported GHES schema
      (3.19 to 3.22) has the field: no version gate.

### Background detail batches

The selected row's missing or old detail reads alone. Later wanted rows
read in batches of at most three, through the provider interface. Each
result holds the same facts as a single detail and is stored in its own
transaction. A missing neighbour does not discard a good result. A row
with another stable identity is rejected before storage. Cancelled reads
can leave complete rows already committed; they cannot leave half a row.

The session keeps the cache lookup pending so commands can run while the
reader is busy. A changed selection replaces a pending lookup. Before a
host read starts, its account, wanted rows, preview and competing reads
must still match. This includes a find or preview read by repo and number.
Focus, dwell, backoff and the current budget must still permit the read.
The lookup itself uses no hourly slot.

An active selected PR preview also reads again 30 seconds after its
stored complete detail read, even if the PR's timestamp, head and CI state
stay the same. For example, a different check can fail while CI stays red.
This applies to previews selected by stable ID and by repository and PR
number, including Activity and Landed. The existing cache lookup resolves
a number to its stored stable ID and complete-detail time. It keeps the
original wish so the selected PR still gets its own request.
Selecting an older detail makes it due after the cursor dwell. Nearby rows
still read only when missing or changed. A preview command alone reads
the cache; the row must also be first in the wanted prefetch list.

The 300-per-hour prefetch cap counts PRs, including starts later cancelled,
not HTTP batches. Dwell, presence, account scope, rate reserve and backoff
still apply, including stored account holds from other processes. A failed
refresh keeps the detail and its read time. A missing PR, one the host
refuses with HTTP 4xx, or one its organization keeps from the token
(SAML SSO, OAuth app restrictions, an IP allow list) is read once: it is not read again
while the view's wishes name it, in any case of its repository name,
and other wanted PRs read meanwhile. A denied PR in a batch
fails only its row; the other PRs of the batch are read one by one. A
PR whose read failed with another host error (an unexpected answer, a
query the host stopped) is read again after 1, then 5, then 30 minutes.
A wish list that no longer names a failed PR forgets the failure, so a
later wish reads it again. The session
forgets these failures and the old wanted rows when the account or its
cache generation changes. A new view must ask for its own rows.
A rate limit found by any prefetch is stored as an account hold before
the result returns, so other processes and sections wait too. Network, server,
authentication, rate-limit and cache failures still pause the queue. A host that stops a costly batch
uses single reads for the rest of the connection. An auth, rate or network
failure stops the batch; it does not start a round of smaller requests.

An automatic selected-preview failure shows a pinned warning while the
stored preview and its age stay visible. A failed nearby prefetch does
not warn a different preview. Reading the same cached detail again does
not clear a host failure. A successful host refresh clears it. A complete
detail read stored by another process also clears it when its time is
newer than the complete detail shown at failure. Without that earlier
time, cached data alone cannot prove recovery. A newer summary alone
does not prove recovery. The warning follows the selected PR and clears
with the account's preview state.

CI-board and landing-run cache reads run in pending session work. Each
view keeps only its latest request. A queued read whose caller left is
skipped; a read already running can finish. Only the current account and
cache generation can deliver the result. The board also checks its
captured scope. Other commands can run while these reads wait. This
changes no host schedule or stored fact.

### First-run section warming

The TUI waits for a verified account and the visible section's load. When
no section, open detail, prefetch, feed or `:next` read runs, it can warm
one first page (at most 10 PRs) in each of the first two other sections.
It skips a section that already has rows or a recorded sync attempt,
including a successful empty answer. It does not warm from an unverified
preload, while away, below the shared budget reserve, or during backoff.

A stored account rate limit also skips optional warming, including for
a section with no schedule row. A visit still starts its normal full
read once the hold ends.

A provider page cap stops after one successful page. A next cursor keeps
that result incomplete. Timeout retries can reduce the page size under
the existing attempt cap. Warm rows use `record_section_page`: no prune,
full-sync time or whole-section total. The section stays not synced. A
visit shows those rows first, then starts the normal full sync. The normal
30-second section target stays. A failed warm read is stored as a section
failure, and a rate limit holds the account's other sections too. No other
warm page starts after an account-wide or network failure.

The queue is bounded to two sections per verified account per session.
A running read is cancelled on account change, focus loss, or a visit to
its target.
No CLI or MCP command starts this optional work.

87. The state of triage rows a cut read did not return (schema step 87, `docs/specs/issues.md` "Built").
    - `issue_state_reads`: what a read of an issue's state alone said,
      after a triage read that did not return it. `sync_ms`: when that
      read of the repo started; `read_ms`: when the state was read;
      `open` and `closed` hold the issue's `updatedAt`
      (`host_updated_ms`); `gone`: the host has no such issue in this
      repo; `left`: a whole read of the repo's open issues did not return
      it. `Cache::record_triage_states` writes it, and removes the
      membership of a closed or gone issue, in one transaction, only
      while that read is the repo's last good one and only for a member
      it did not return. A whole read writes `left` before it prunes.
    - It holds for an open row only, until a newer read of the issue:
      `closed` by the host's times (a later `updatedAt`; of the same
      update, the later read), `gone` and `left` by Git Console's. The write of
      the newer row deletes it, with a clock step in mind. Until then
      `read_issues` gives the row closed with no reason, no time and no
      closer, or leaves it open with `StoredIssue::state_read`, and
      `StoredIssue::standing` says not known. It is never written into
      `issues`: a row is one read's facts.
    - What a triage row says (`triage::Known`) is computed when it is
      read. A member the repo's last good read returned (`last_seen_ms`
      at or after its `last_synced_at_ms`) or whose `open` state read is
      from that read (`sync_ms`) is known to be open; any other is not
      known. Its facts are current only when `issue_triage_facts.
      updated_ms` is not before the newest update known: the issue row's,
      and the state read's.
    - `issue_triage_facts.updated_ms`: the `updatedAt` the facts' read
      saw. NULL: not known, so not current. The step fills it from the
      issue row only where both are of one read (`fetched_at_ms`). A read
      of the issue alone moves the issue row, never this one.
    - A read that is not whole prunes nothing (rule 78 said that it
      prunes the rows it covers). The daily prune keeps
      an issue with a decision staged or claimed by a send.
    - `triage_repos.labels_json` can hold more than 100 names: the known
      intake and "needs info" names GitHub found past the first 100.
    - `issues.parent_json` and `duplicate_of_json`: a read that an
      access error kept from them writes NULL (not known) after a newer
      update, and keeps the stored value on the same one.
88. The state of a PR that left its sections (schema step 88). A
    PR that merges leaves "My open PRs" and "Needs my review"; nothing
    read its row again, and search, the preview, `pr status` and x-ray
    said "open" while Landed said it merged.
    - After a section's sync, the pass reads by node ID the state of the
      rows that no section holds, that are not merged (merged is final)
      and that are due, however old their fetch: the daily prune bounds
      what is stored, and a row it keeps past the retention because the
      change log holds it as followed must not keep a stale state:
      at most 100 in one request (1 point), never asked first (the last
      fetched first), then the longest due. No row due: no request.
    - `pull_requests.state_next_ms`: not asked again before then. 15
      minutes after "open", and after no answer (an organization hides
      the PR). One day after "closed", since the PR can be opened again,
      and for a PR the host no longer returns. A closed row never asked
      is due one day after its fetch. 5 minutes after a read that failed,
      so a batch that fails does not keep the rest from being asked; a
      rate limit and a refused token move nothing.
    - A gone PR costs nothing more: GitHub answers it with `null` and a
      `NOT_FOUND` that names its place, and the rest of the batch comes
      with it (`Client::graphql_nodes`). So a read is all or nothing. Any
      other error in the answer fails it, and a rate limit wins.
    - The pass claims the `sync_state` scope `states` for 60 s in the
      transaction that reads the due rows, so two processes never ask for
      one row, and gives it back after a read that left no more. After a
      failure and after a full batch the claim stays to its end. A stored
      rate limit holds the pass, and its own rate limit holds the account
      (rule 12). A failure changes no state and does not fail the sync; a
      rate limit or a refused token stops it.
    - `pull_requests.state_read_ms`: the start of the last such read
      whose answer is stored. `state_fetched`: what the stored fetch said,
      while the state is another one; NULL: the fetch said it too. Only
      the state and these are written, never `fetched_at_ms` or
      `updated_at_ms`: the other facts are as old as they were, and every
      view says their age. The read after an incomplete walk (rule 6)
      stores its states and next times the same way, each answer as it
      comes.
    - A state read never replaces the state of a fetch or a read that
      started later. A fetch that started before the state read keeps
      the state and stores its other facts, also with a newer
      `updatedAt`. Merged is final at the host: nothing turns a merged
      row back. Closed is not: a later fetch or read opens it. A stored
      time far ahead is from before a backward clock step.
    - A hidden, missing or partial answer changes no state. Retention
      still counts from the fetch.
    - What reads the older facts beside the newer state says so, from
      `state_fetched`, never from comparing times: a fetch of a merged PR
      can start just before the pass. A detail with no merge or close
      time is from before the PR ended (`journey::before_end`): the
      journey says "not read" for each stage that had not happened then,
      and gives no draft, queue or removal counts; `pr status` gives no
      blockers, and its merge state, mergeable and queue are unknown. An
      end time in a detail whose PR was open at the last fetch is of an
      earlier close. `updated_at_ms` is then not the PR's last update:
      closing links stored for it are not the merged PR's (rules 54 and
      81), and the landed sync reads them again. The PR of a push by its branch (rule 60) counts such a PR as
      open at its `updated_at_ms`, as the fetch said.
    - `doctor --verify` compares only PRs whose `updatedAt` is the
      host's: a PR that ended since its fetch is "changed since".
    - Alerts, snoozes, change tints and `:next` read sections; the pass
      reads only PRs outside them, and moves none of their facts.
89. The failed jobs of a run (schema step 89).
    - `workflow_runs.failed_jobs`: the failed jobs of the stored attempt
      (`attempts/{n}/jobs`, every page), as a JSON array in the host's
      order: `{id, name, status, conclusion, started_at_ms,
      completed_at_ms}`, host text, NULL where the host said nothing.
      `[]`: none failed. NULL: not read. `jobs` is written with it.
    - Stored only for the attempt the row holds, only when the row said
      that it ended before the jobs were asked for, and only when each job
      ended: the jobs then do not change, and none is missing. A sync that
      ends the run while they are read changes nothing. The database
      refuses them on a run that has not ended. A run whose jobs are
      stored is not asked again. A new attempt sets both to NULL. A failed read, or
      part of a list, stores nothing.
    - A job failed when its conclusion is `failure`, `timed_out` or
      `startup_failure`, as a run fails.
    - `jobs` 0 takes only a cancelled run out of a landing's CI and the
      window's counts (rule 64). A failed run with no job failed.
90. What each commit of the stored chain reverts (schema step 90).
    `main_chain.reverts_known` (0: not read, or GitHub did not answer
    for its PR yet; 1; 2: not known, and not
    asked again: the host's repo has no such commit, or its message names
    a revert that Git Console cannot read, rule 23) and `reverts_oid`, as for
    landings (rule 23): the sync's walks read the message of every first parent, also of
    one no event landed. GitHub sends no event for some merges (cli/cli
    #14837), a force push lands only its tip, and a commit can land
    between the read of the events and the read of the tip. Before, each
    was a gap, and every unreleased row below it read "not known" for up
    to 30 days.
    - Written with the chain, and from stored landings (a landing can come
      after its chain row); never changed once known: a commit's message
      does not change.
    - A chain from before the step takes its landings' reverts. Another
      row stays unread until a walk passes it; each sync also reads one
      page of history from the highest unread commit
      (`LandedWork::chain_unread`; 1 point), and a failure fails no sync.
    - A message that names several commits keeps each (rule 97).
    - A message that names a revert Git Console cannot read (rule 23) makes its
      row 2: a gap, so a change below it up to the claim's end is not
      known, never released or not released. Its landing's row is
      0. A sync does not ask its history again: the message does not
      change. Schema step 116 asked those of an older build once more
      (rule 117). Other rows stored by an older build keep what was read then (only the
      first ID, or none) until they leave the store, also when a chain
      row takes a landing's link: an old landing (1, the first ID) can
      fill a new chain gap in the same write.
    - `main_chain_unread` (`repo_db_id, seq` WHERE `reverts_known <> 1`)
      holds the gaps, `main_chain_reverts` the reverts.
      `landed_reverts_unread` on `landed_commits (repo_db_id) WHERE
      reverts_known = 0`: the repos with a landing whose own link is
      unread and that has no chain row. One read takes the reverts, the gaps and these repos for
      every repo (`all_reverts`). Before, whether a repo holds an unread
      link read every landed row of it.

91. What the stored runs lists say (schema step 91):
    `landed_sync.push_kept_ms`, `queue_kept_ms`, `push_read_ms` and
    `queue_read_ms`. See rule 28 ("What a runs list says"). NULL in a
    cache from before: the kept start is `*_since_ms`, and no commit is
    covered until a list answers again. A CHECK refuses a kept start above
    the read's own.

93. The viewer's unsent review (schema step 93).
    `pr_detail_state.pending_review_json`: the account's own review that
    is not sent yet, as the detail read saw it. GitHub calls it a
    `PENDING` review and shows it to its writer alone, so
    `reviews(first: 1, states: PENDING)` gives the account's own, or
    none. A JSON array of at most one `{id, comments, created, updated}`:
    the review's node ID, its comment count as GitHub gives it, and
    GitHub's `createdAt` and `updatedAt`. `[]`: none.
    - NULL: not asked (a detail stored before this step, or a read whose
      answer did not hold the field). That is not "none": the PR view
      shows no line, and records say `unknown`.
    - Each detail write replaces it with what its read said, NULL too. A
      read that did not ask never keeps an older answer: a pending review
      is sent or dropped without a change to the PR, so an old answer can
      be false. An older read changes nothing, as for the other detail
      parts.
    - A CHECK refuses more than one review, a part that is missing or of
      another type, an empty ID, a count below 0 and a time not above 0.
    - Git Console only reads it. It never sends, submits or drops it.
94. The head of each closing PR (schema step 94).
    `issue_fixes.head_oid`: the PR's `headRefOid`, from the same answer as
    its `statusCheckRollup`. In `issue_links.links_json` each PR has it as
    `head`, from the rollups query (`commits(last: 1) { commit { oid } }`).
    - NULL, or no `head`: not read (a row stored before this step, or an
      answer without it). It is no commit, and no check answers for it.
    - A CHECK takes only 40 or 64 lower-case hex digits; the links' read
      (`links::from_stored`) refuses another `head`. The reads keep a
      value Git Console cannot read as NULL, never a guess.
    - The check answers by the same rule as for the row's own view. Its
      count of waiting workflows is of its own time: on an unchanged
      head and rollup it can be stale, as in the row's view. A check
      that found no checks and none waiting less than `SETTLES_MS` after
      the PR's update answers nothing: only a section member is
      checked again, and a linked PR may be none.
    - `head` is the last of `commits(last: 1)`. GitHub lists at most 250
      commits of a PR, so on a PR with more it may not be the head. It is
      then another commit than the one the check read, and the PR stays
      "not checked".
    - It costs nothing: on cli/cli (2026-11-26) a dry run of both queries
      costs 1 point with the field and without it.
95. An issue's status (schema step 95).
    `issues.status_json`: GitHub's `Issue.status` as the row's read gave
    it, `{name, category}`: the name the repo gives it and its category's
    key, both verbatim (host text). JSON `null`: GitHub names none.
    - NULL: not read (a GitHub Enterprise Server, which has no issue
      statuses; a status with no name or no category; a row stored before
      this step). That is not "none": the views show no line, and records
      say `unknown`.
    - Each row write replaces it with what its read said, NULL too: a
      read that did not ask leaves it not known, as for `fields_json`.
    - A category key Git Console does not know is stored as it is: the status
      keeps its name, and only the category reads as not known.
    - A CHECK takes only JSON `null`, or an object whose `name` and
      `category` are non-empty text.
96. A person reviewed a landed PR (schema step 96).
    `landed_commits.pr_person_reviewed`, read with the PR's other facts
    (rule 38) in the same query: `reviews(last: 10, states: [APPROVED,
    CHANGES_REQUESTED, COMMENTED, DISMISSED])` with `totalCount` and each
    review's `author { __typename login }`.
    - 1: a review by a person's account (`User`, or an imported
      `Mannequin`) that is not the PR author's, in any of those states.
    - 0: the answer holds every review, and each is a bot's or the PR
      author's own (a reply in a thread is a review too).
    - NULL: not known. A row stored before this step, a row whose facts
      come from a stored PR and not from the landed sync, more reviews
      than the page with no person in it, a review with no account or of
      another type, or a PR with no author. Never "no".
    - A CHECK takes 0 or 1 only, and only with a stored title (rule 38).
    - Landed's `is:unreviewed` reads it (`LandedRow::unreviewed`). A
      change with no PR (a direct push, a force push) matches: it had no
      review. A filter only: no row shows a mark for it.
    - It costs no point in the merged lists (50 PRs a page); a page took
      about 0.6 s more on cli/cli (2026-11-26). In the commit's PRs query
      it adds one connection per PR, so that query asks 24 commits (144
      connections: 1 point) where it asked 25 (150 would cost 2).
97. The commits that a squash of several reverts reverts (schema step 97). A message with two or more distinct whole IDs (rule 23) stores
    each one: `landed_revert_targets` for a landing, `chain_revert_targets`
    for a chain row (rule 90), each `(repo_db_id, oid, target_oid)`. The
    commit's own row then says `reverts_known = 1` and `reverts_oid`
    NULL. A message with one ID keeps it in `reverts_oid`, as before.
    - Each ID is a link, as one in `reverts_oid` is: `all_reverts` reads
      both, so each target reads reverted (or in a release, rule 23), and
      the row is no gap. Before, such a row was not known, and every
      change below it up to its release read "not known".
    - An ID that is not a stored commit links nothing: a squash of two
      reverts of the PR's own commits reverts nothing on the branch. The
      IDs are matched when read, not when stored: a commit stored later
      (an older page below the chain) is linked from then on, as for one
      ID.
    - A landed row names the newest target on the branch in `reverts`,
      the others in `reverts_also` (newest on the chain first). `is:revert`
      matches it.
    - A foreign key to the commit's row deletes the list with the row.
      A trigger refuses a list under a row that is not `reverts_known = 1`
      with `reverts_oid` NULL, and one deletes the list when the row
      leaves that state. A landing write replaces its list; a chain row
      takes its landing's list, as it takes `reverts_oid`.
    - Rows stored before this step stay as they were: such a commit was
      stored not known (0 on a landing, 2 on the chain), and stays not
      known until it leaves the store.
    - A repo's resync takes both lists with their rows. Before, it
      left them behind, and the commit read as "reverts nothing" for
      good.
98. A run's first attempt (schema step 98, ADR 0037).
    `workflow_runs.first_started_ms`, `first_ended_ms` and
    `first_conclusion`: attempt 1's `run_started_at`, its `updated_at`
    once it ended, and its conclusion, as Git Console first saw them. The runs
    list gives only a run's newest attempt, and a re-run replaces
    `started_at_ms`, `updated_at_ms` and `conclusion` with the new
    attempt's. These three stay: they are the history of "how long a
    first attempt takes" (doc 72, section 6).
    - Set only from a read of attempt 1 that GitHub named
      (`run_attempt` 1, `WorkflowRun::attempt_given`), and never
      replaced. The upsert takes no attempt below the stored one, so an
      old copy of attempt 1 changes nothing after a re-run. A host that
      gives no `run_attempt` (#406 met one), or 0, is stored at attempt 1
      as before, but its times can be a later attempt's: `first_*` stay
      NULL.
    - NULL: not known. Git Console first saw a later attempt, or attempt 1 had
      not started (the start) or not ended (the end) when Git Console last saw
      it. Never the newest attempt's times.
    - The end and the conclusion are both set or both NULL (a CHECK); a
      conclusion is never empty. A cancelled attempt 1 keeps its times and
      says `cancelled`: it is no green first attempt.
    - The step gives a row stored at attempt 1 its own times (they are attempt
      1's); a row at a later attempt gets none. Upgraded rows take the last
      `updated_at` Git Console saw, where the live path keeps the first. Limit:
      a row that a host without `run_attempt` stored before the step reads as
      attempt 1, and the step takes its times; Git Console cannot tell
      (github.com always gives `run_attempt`).
    - A repo's resync keeps them: the new read cannot give attempt 1
      back for a run re-run since. What Git Console saw first wins: the kept
      values, also over an end and a conclusion the new read says otherwise;
      the new read's own attempt 1 fills only what Git Console had not seen.
    - "Passed when run again" reads `first_conclusion` (`run_again`): a run without it is not known, never "passed the first
      time". `history.db` (ADR 0037) and the CI "done by" line (doc 72,
      slice 5) will read the times.
99. Landed rows by PR number (schema step 99). No new data: it
    changes plans only.
    - `landed_by_pr ON landed_commits (repo_db_id, pr_number) WHERE
      pr_state = 'pr'`: a PR's landing (`read::pr_landing`) finds the PR's
      rows without reading every landed row of the repo. The Following
      read asks for it once per merged PR it holds, muted ones too (for
      the end time).
    - The merge commit half of the same read uses the key (`repo_db_id,
      oid`). `read::PR_LANDING_FILTER` picks the rows by two lookups
      (`c.rowid IN (... UNION ALL ...)`): written as one `OR` beside the
      feed's joins, SQLite still read every landed row of the repo. It
      keeps `pr_state = 'pr'` word for word;
      `a_landing_is_read_by_its_indexes` checks the plan on a fresh cache
      and with a busy cache's statistics.
    - On a copy of a real cache (2,276 landed rows in one repo), 200
      landings took about 110 ms before and under 10 ms after
      (sqlite3 3.51, wall clock with the process start).
100. The change log of what is followed (schema step 100, ADR
    0036; `docs/specs/follow.md`, section 3).
    `changes`: one row per followed change, by its key (`pr:` or `issue:` with the host's IDs),
    with `began_ms` (when its log began), `passed_ms` (when a pass last
    wrote it: on a change, else at most daily), `gone_ms` (when a pass did
    not find it; NULL: the last one did) and its last standing and review
    decision (`standing_json`: stage, track, why, CI on main, release,
    review). `change_events`: one row per fact a pass found, or change of
    the review decision, `(key, pr, kind, subject)` unique, with `seq`
    (AUTOINCREMENT: never reused while the cache lives; a rebuild starts
    it again), `pr` (the PR it is about: the change, or an issue's fix),
    the host's time when it gave one (`host_ms`), when Git Console saw it
    (`seen_ms`) and `silent`.
    - One writer: the log's pass (`write::follow_pass`), one IMMEDIATE
      transaction after a sync, from stored reads only. The same facts
      twice, or two processes, store one event (`ON CONFLICT DO
      NOTHING`).
    - `silent`: a change's first pass is its baseline, and so is the first
      pass that finds it after one that did not (`gone_ms`: it begins
      again); a fact the host dates before `began_ms` is no news.
    - Derived state: not kept over a rebuild (not in `KEPT`); the first
      pass after one is a silent baseline. The daily prune drops a change
      90 days after its last pass, with its events (ON DELETE CASCADE);
      the events of a change still followed stay, or a pruned fact would
      come back as news.
    - `meta` `change_log_alerted_seq`: the last event taken for an alert,
      over every process (`write::take_log_news`, one IMMEDIATE
      transaction). It only grows, and goes with the log at a
      rebuild. Missing: no process took one yet; the first take sets it
      to the log's newest event and takes nothing.
101. Shipped's census (schema step 101, `docs/specs/follow.md`
    section 5). One census at a time, stored whole by `record_census`:
    a new read deletes the old rows and writes its own in one
    transaction, and a failed read writes nothing.
    - `census` (one row, `only = 1`): `days` (7, 30 or 90; a CHECK), the window
      `from_ms` and `to_ms` (both ends included, whole seconds) and
      `read_at_ms` (the read's start, Git Console's clock).
    - `census_searches`: per search (`merged`, `closed` without a merge,
      `created` in the window, `open_before`: still open, opened before
      it) GitHub's `issueCount` summed over the window's slices
      (`total`), the distinct rows read (`read`) and the rows GitHub
      listed as `null` or kept a part of from the token (`hidden`). A
      search is complete only when `read` equals `total` and `hidden` is
      0: complete for what this token can see, since GitHub leaves the
      repos it cannot reach out of the count too.
    - `census_prs`: each PR once, keyed by repo and number, as the last
      search that listed it gave it, except that a merged PR stays merged
      (an old copy of the index can say open). `in_merged`, `in_closed`,
      `in_created` and `in_open_before` say which searches listed it; a
      count is of its search's rows. `labels_json` is a JSON array of
      names; `labels_whole` 0 when a label was hidden or GitHub had more
      than the page (100): a label filter cannot then say the PR lacks
      one. Branch and label names are host text. CHECKs: a merge time only on a merged
      PR and always on one, a merged search's row is merged, a merge
      commit of 40 or 64 lower-case hex digits, at least one search.
    - The read of `gic shipped` computes each row's standing in its own
      read transaction (`standing::of`): a merged PR from its landing
      (`pr_landing`, by number or by the census's merge commit) with the
      stored row and detail when Git Console holds them in the same state, else
      with the census's facts and every other fact not known (its
      `since_ms` then the census's `mergedAt`, for a stage that starts at
      the merge); an open PR from its stored row and detail only; a PR
      closed without a merge has none. Whether a release holds a merged
      PR comes from its tip's placement (`shipped::release_unknown`), not
      from the track: a failing CI on main comes first in the track.
    - The daily prune keeps every repo that `census_prs` names (its rows
      would go with the repo).
102. The review wait in place (schema step 102; `review_wait` in
    core, `docs/specs/design.md`).
    ```sql
    CREATE TABLE review_wait_reads (       -- a repo's last read, at most daily
      repo_db_id INTEGER PRIMARY KEY REFERENCES repos ON DELETE CASCADE,
      branch TEXT NOT NULL,                -- the base the PRs merged into
      read_ms INTEGER NOT NULL,            -- when the last read started
      whole INTEGER NOT NULL,              -- 1: every page, no error
      from_ms INTEGER, to_ms INTEGER,      -- the window read whole; NULL: none
      error TEXT);                         -- the last read's error; NULL when whole
    CREATE TABLE review_wait_prs (         -- PRs merged in that window
      repo_db_id INTEGER NOT NULL REFERENCES review_wait_reads ON DELETE CASCADE,
      number INTEGER NOT NULL, created_at_ms INTEGER NOT NULL,
      merged_at_ms INTEGER NOT NULL, author_login TEXT,
      switches_json TEXT NOT NULL,         -- first ready and draft events: kind, at_ms
      switches_total INTEGER NOT NULL,     -- GitHub's count; more than listed: cut
      reviews_json TEXT NOT NULL,          -- first reviews: login, kind, state, at_ms
      reviews_total INTEGER NOT NULL,      -- GitHub's count; more than listed: cut
      PRIMARY KEY (repo_db_id, number));
    CREATE INDEX review_wait_prs_time ON review_wait_prs (repo_db_id, merged_at_ms);
    ```
    - One writer per outcome: a whole read (`write::record_review_waits`)
      replaces the repo's PRs and its window in one IMMEDIATE
      transaction. A failed or partial read
      (`write::record_review_waits_failed`) stores no PR, keeps the PRs
      and the window of the read before, and sets `whole` to 0 with its
      error: the read gives no number from part of a window. A failed
      read for another branch drops the window and the PRs. A read that
      started before the stored one changes nothing.
    - `read_ms` holds the read to once a day per repo, failed reads too.
    - The read (`read::REVIEW_WAIT_SQL`) walks `review_wait_prs_time`
      (`INDEXED BY`) for one repo's window
      (`the_review_wait_read_walks_one_repos_prs`, fresh and with a busy
      cache's statistics). Only `get_pr` reads it, for a PR that waits
      for review.
    - The daily prune drops PRs merged over 30 days ago and moves
      `from_ms` up with them, and drops a read that started over 30 days
      ago. A repo's rows go with the repo (ON DELETE CASCADE).
    - Host data, not derived: not in `KEPT`; a rebuild reads it again.
103. A prerelease is a stop on the way (schema step 103;
    `docs/specs/follow.md` section 1).
    `landed_sync.tags_only_prereleases`: the last good read of releases
    came to the end of the repo's list (every page, the releases older
    than the reach too), and each release with a version in its name is
    a prerelease (`TagList::only_prereleases`). NULL: not read since the
    step, which says no such thing. A CHECK keeps it NULL until
    `tags_source` is known.
    - `release_tags.prerelease` stays GitHub's flag, as the host said it.
      `release_tags.latest` (founder 2026-12-05) is GitHub's Latest mark
      (`isLatest`; 0 for a tag); a row stored before the step says 0
      until the next read of releases replaces the list. The read
      (`read::release_tags`) adds the name rule (`landed::is_prerelease`:
      never for the Latest release), so every reader sees one meaning,
      also of rows stored before the step.
    - `meta.prereleases_from_ms`: when a cache that held a `released`
      event took the step (SQLite's clock, UTC ms). Such an event
      followed the rule in older builds, where the first release that held
      a change, a prerelease too, was its release. `follow_pass` reads it: a `prereleased` event for a tag the log told as
      `released` is silent, and so is a stable release published before
      this time when the log told another tag of the change as
      `released` before it. A new cache has no row: no event of the old
      rule.
    - `change_events.kind` takes `prereleased`. SQLite cannot change a
      CHECK, so the step makes the table again, copies its rows with
      their `seq`, and keeps its AUTOINCREMENT sequence: a `seq` the
      prune removed is never given again, and a reader's cursor stays
      valid (`step_103_keeps_the_change_log_and_its_sequence`).
104. The checks a landing's rollup passed (schema step 104;
    `follow.md` section 1).
    ```sql
    ALTER TABLE landed_commits ADD COLUMN rollup_passed TEXT;  -- [{name, checks}]; NULL: not read
    ```
    - `rollup_passed` lists the checks outside the push runs that
      passed, by the names that `rollup_failed` uses (app, workflow or
      status context), each with its checks that ran and passed
      (`checks`; a status's is its context): each newest run of the
      group ended in success or neutral, or was skipped, and one ran; a
      status passed with `SUCCESS` (`landed::passing_checks`). One that
      runs, waits, failed or was cancelled did not pass. Runs of push
      and merge-queue workflows are left out, as `rollup_failed` leaves
      them out: a workflow of one name can run on two events. Read with the same contexts as the failed lists, for any
      read rollup. A rollup read with a new state sets it to NULL, as
      it does the failed lists; a read of a rollup that still passed
      keeps it (a landing in its first hour is read
      each sync, with no contexts).
    - `rollup_failed` entries name the checks that
      failed (`checks`). A check outside the push runs that failed is
      green again only on a later landing whose list names its group
      with each of those checks (`FailedGroup::passed_in`): a rollup
      that passed alone does not say that the check ran there, and a
      group can pass with the failed check skipped (rule 65). An
      entry stored without `checks`, or a red in `rollup_failed_push`,
      no list clears. The row's red streak (`RollupResults`) and Health
      (`window_health`) read it alike.
    - Due (`LandedWork::passed_due`, `landed::passed_due`): per red of a
      check that a list can clear, up to that check's next red, when no
      landing between clears it, the oldest 5 landings between with a
      settled rollup (passed or failed) whose list is NULL, the newest
      red first. They share the 20 commits a sync whose contexts it
      reads, after the failing rollups (rule 65).
    - Host data, not derived. A cache from before the step has NULL in
      every row: those landings are read again as they are due.
105. A quiet default branch (schema step 105).
    ```sql
    ALTER TABLE landed_sync ADD COLUMN tip_at_ms INTEGER
      CHECK (tip_at_ms IS NULL OR branch IS NOT NULL);
    ALTER TABLE landed_sync ADD COLUMN tip_read_ms INTEGER
      CHECK ((tip_read_ms IS NULL) = (tip_at_ms IS NULL));
    ```
    - A landed sync that finds no landing to map in reach (no landing
      event on the default branch, or on any ref while the branch is
      not known, and no landed commit in reach) reads no history. In older builds such a sync recorded a success that read nothing, and a repo
      with no push in reach never got its branch: the CI board counted
      it not known with no reason. Now, when `tip_read_ms` is NULL or
      older than `landed::TIP_REFRESH` (1 day), it reads
      `defaultBranchRef { name target { oid committedDate } }`
      (`Provider::default_tip`, 1 point, no history page) and stores
      the branch, the tip's commit time as the host said it
      (`tip_at_ms`) and the sync's start (`tip_read_ms`)
      (`TipRead::Quiet`). A quiet sync within the day keeps them and
      reads nothing (`TipRead::Keep`). A sync that walks the history or
      maps landings sets both to NULL (`TipRead::Clear`): the tip moved
      on. So a quiet repo costs 1 point a day.
    - The daily read follows a renamed default branch (`master` to
      `main`): `branch = coalesce(excluded.branch, landed_sync.branch)`
      stores the new name, and the next sync walks the pushes to it.
      Before the read the walk looks for pushes to the old name only.
    - It is the commit time, not when the commit was pushed: GitHub
      keeps no push time. No landing, run or CI result is made from it:
      the branch's CI stays not known, never passing.
    - A failed read fails the repo's landed sync, as other reads there
      do: a tip read that keeps failing keeps the repo's landed sync
      failing. The row keeps its branch, times and last success, and
      `last_error` says why. An empty repo (no default branch) stores
      nothing (`TipRead::Clear`) and is read again at each quiet sync.
    - The CHECKs keep both NULL until `branch` is known, and set or
      NULL together.
    - Readers, both by one rule: a stored tip whose last landed sync did
      not fail (it may not have mapped a new push) and whose read is not
      older than `landed::TIP_SHOWN` (2 days: the refresh period and a
      day of margin for an app that was not running; an older read may
      name a moved or renamed branch). The CI board's `quiet`
      (`ci::QuietBranch`): a branch of my world with no landed row in
      reach, one muted line each under DEFAULT BRANCHES, filtered by the
      board's filter (`filter::QuietItem`), at most 5 and then one line
      `N more quiet branches`. Landed's `last_commit_ms`: an empty
      window of one repo with no landing stored, and no people terms in
      the scope.
    - Host data, not derived: not in `KEPT`; a rebuild reads it again.
106. Auto-merge with the row, and the claim of followed details (schema
    step 106; `follow.md` sections 1 and 2).
    ```sql
    ALTER TABLE pull_requests ADD COLUMN auto_merge TEXT
      CHECK (auto_merge IN ('off', 'on'));
    ALTER TABLE pull_requests ADD COLUMN auto_merge_enabled_ms INTEGER
      CHECK (auto_merge_enabled_ms IS NULL OR auto_merge IS 'on');
    ALTER TABLE pull_requests ADD COLUMN auto_merge_head TEXT;
    ALTER TABLE pull_requests ADD COLUMN auto_merge_at_ms INTEGER
      CHECK (auto_merge IS NULL OR auto_merge_at_ms IS NOT NULL);
    ALTER TABLE pull_requests ADD COLUMN follow_read_ms INTEGER;
    CREATE INDEX pr_follow_read ON pull_requests (follow_read_ms)
      WHERE follow_read_ms IS NOT NULL;
    ```
    - The list's fields ask for `autoMergeRequest { enabledAt }` (the
      same GraphQL cost: 2 points for 50 PRs and 3 for 100, before and
      after, `repo:cli/cli is:pr is:open`, 2026-12-06), and so does the
      detail, which reads the list's fields too. Both write the columns
      with the other details (`write::record_auto_merge`), so the newest
      read that asked wins, by its start, and an older read never
      replaces it. A read that did not ask keeps them; a failed or
      partial read writes nothing. They keep the head they were read
      for, as `mergeable` does (rule 33): a read of another head shows
      none. `merge::auto_merge` takes the newer of the row's and the
      detail's `MergeFacts::auto_merge` (a detail stored before the
      step has it only there).
    - `follow_read_ms`: when the world sync last claimed the PR's
      detail read as a followed PR that no list read saw within the
      detail's limit (`write::claim_follow_details`; a section's
      `section_members.last_seen_ms`). A claim holds for that limit
      (1 hour), also when its read fails; the claims of the last hour,
      over every process, count against the hourly cap. Each world sync
      counts them; `pr_follow_read` holds only the claimed rows, so the
      count reads no other. A read before the IMMEDIATE transaction
      finds most syncs with nothing due and takes no write lock.
    - CHECKs: `auto_merge` is `off` or `on`; `auto_merge_enabled_ms`
      only with `on`; `auto_merge_at_ms` with every value. A cache from
      before the step has NULL: auto-merge comes from the detail until
      the next list read.
107. The claim of a followed issue's read (schema step 107;
    `follow.md` section 2).
    ```sql
    ALTER TABLE issues ADD COLUMN follow_read_ms INTEGER
      CHECK (follow_read_ms IS NULL OR follow_read_ms >= 0);
    CREATE INDEX issue_follow_read ON issues (follow_read_ms)
      WHERE follow_read_ms IS NOT NULL;
    ```
    - `follow_read_ms`: when the world sync last claimed the read of the
      issue's closing PRs, as a followed issue (not muted, not ended)
      whose `fixes_at_ms` is over an hour old
      (`write::claim_follow_issues`). A claim holds for that hour
      (`events::FOLLOW_ISSUE_EVERY_MS`), also when its read fails; the
      claims of the last hour, over every process, count against the
      hourly cap. Each world sync with a followed issue counts them;
      `issue_follow_read` holds only the claimed rows, so the count reads
      no other. A read on the reader thread first
      (`write::follow_issues_to_claim`) picks the issues that have not
      ended and finds most syncs with nothing due, so they take no write
      lock. The IMMEDIATE transaction then asks again whether each is due
      and has not ended. A row with `moved_to` is never claimed.
    - The read itself is the issue view's (`issue_records::read_issue`),
      stored by rule 74: it moves `fixes_at_ms` only when its closing PRs
      win there. NULL: never claimed. Not in `KEPT`: a rebuild starts
      with no claims.
108. Facts an answer did not give whole (schema step 108).
    ```sql
    ALTER TABLE pull_requests ADD COLUMN labels_whole INTEGER NOT NULL DEFAULT 1
      CHECK (labels_whole IN (0, 1));
    ALTER TABLE pr_viewed ADD COLUMN read_ms INTEGER;
    ```
    - A list answer that gives no `body` keeps the stored body; only a
      body the answer gives, `""` too, replaces it. A PR first seen
      without its body stores none until a read gives it.
    - `labels_whole` 1: the list holds every label GitHub counts
      (`labels { totalCount }`), and none is `null`. A row from before
      the step has 1.
    - A label list the answer gives replaces the stored labels, whole or
      not: a label it gives is on the PR. A list with a `null` label, or
      fewer labels than `totalCount` (more than the page of 100), stores
      the labels it gave with 0. An empty whole list clears them.
    - An answer with no label list keeps the stored labels, with 0: a
      newer read did not confirm them, and the row's age moves on.
    - A filter term on a label not in a list that is not whole matches
      neither the term nor its negation. `gic verify` compares labels
      only when both sides are whole.
    - `read_ms`: the start of the last read that wrote the Viewed marks;
      it orders the reads. `fetched_at_ms` is the age of the oldest mark:
      a cut read of the same head keeps the marks it did not read, and
      moves `fetched_at_ms` only when it read every stored path again.
      The read after a send of marks drops the stored marks of the sent
      paths that it does not give, and sets `complete` to 0: a mark from
      before the send is not current. A `files: null` answer for a PR
      that changes files is cut, never "no marks". NULL: stored before the step; the order is then
      `fetched_at_ms`.

109. Releases before the reach, for the release rhythm (schema step
    109; `design.md`, "Release rhythm").
    ```sql
    ALTER TABLE release_tags ADD COLUMN branch_point INTEGER
      CHECK (branch_point IS NULL
             OR (branch_point >= 0 AND moving = 0 AND (prerelease = 0 OR latest = 1)));
    ALTER TABLE release_tags ADD COLUMN line_known INTEGER
      CHECK (line_known IS NULL OR (line_known IN (0, 1) AND branch_point IS NOT NULL));
    ```
    - `release_tags` also holds releases published before the reach: the
      read goes on until the list holds 6 batches of releases that can
      start a line (`release_rhythm::read_enough`: a stable semver `.0`
      while every stable name read is semver; else any stable release,
      and then 7), at most 4 pages. A release stored as moving counts
      in neither. The read stops at the
      release that completes them; the list is whole from the oldest
      release it looked at (by creation), or from the oldest release
      ever when the pages ended. Such a release has a `base_seq` only as
      rule 114 says. A release
      keeps its `base_seq` when the prune removes its chain row
      (`unreleased` counts from it). The rhythm never reads `base_seq`.
    - When every stable name in the whole part is semver (`v1.35.8`,
      `1.35.8`), the name says the line: no column, no query
      (`release_rhythm::by_version`). Else every stable release in the
      whole part, in the reach and before it, semver or not, gets
      `branch_point`: the commits of the default branch it
      holds, as the count of the tip's history less GitHub's `aheadBy`
      of a compare with the tip (`Ref.compare`, the tip's oid as head).
      It stays the same when the tip moves, so a stored one is kept for
      the release at the same commit. `line_known` 1: the branch point
      has more commits than the tip has up to `tags_complete_from_ms`
      (`history(until:)`), so its line started in the whole part; 0: not.
    - One GraphQL query reads the missing branch points, newest first, at
      most 25, and the count up to the start. It runs only when such a
      release has no stored branch point, or `tags_complete_from_ms`
      moved; else the read keeps the stored ones and asks nothing. One
      query per read: the next reads ask for the rest of a larger
      window, and until then the rhythm says `unplaced`.
    - A failed query never fails the read of releases: the new list is
      stored, each release keeps its stored branch point, and
      `line_known` stays only while `tags_complete_from_ms` stays; else
      NULL. A failed read of releases keeps every stored row.
    - NULL in both: every release of a repo whose names are all semver,
      every prerelease and moving tag, every release before the whole
      part, every row stored before the step, and a branch point not
      read yet. A list
      of git tags keeps only those in the reach, as before.
110. A plain tag beside the releases (schema step 110).
    ```sql
    ALTER TABLE landed_sync ADD COLUMN bare_tag TEXT
      CHECK (bare_tag IS NULL OR (bare_tag <> '' AND tags_source IS 'releases'));
    ALTER TABLE landed_sync ADD COLUMN bare_tag_oid TEXT
      CHECK ((bare_tag_oid IS NULL) = (bare_tag IS NULL)
             AND (bare_tag_oid IS NULL
                  OR (length(bare_tag_oid) IN (40, 64) AND bare_tag_oid NOT GLOB '*[^0-9a-f]*')));
    ALTER TABLE landed_sync ADD COLUMN bare_tag_ms INTEGER
      CHECK ((bare_tag_ms IS NULL) = (bare_tag IS NULL));
    ```
    - A repo with GitHub Releases can ship by plain tags (rust-random/rand
      `0.10.5`, rust-lang/regex, rust-lang/rustfmt, 2026-12-30). The read
      of releases also gets the 20 newest tags by commit time, in the same
      query and for the same point. `landed::bare_tag` picks the newest that
      is a stable version, is named like one of the releases (the same text
      before the number, a `v` aside), is on no commit a release names, and
      is not older than the oldest release read.
    - It is never called a release: no view names it as one. A commit it may
      hold (by its place on the stored chain; else its commit's time plus
      10 minutes is not before the landing) has a release that is not known,
      never `NotYet`; and what waits to ship is not known (`unplaced`, with
      its name).
    - Written with each good read of the releases; a read that finds none
      clears it, a failed read keeps it.
111. When "merged into another branch" is known. The base's name is
    not enough: a layer of a stack lands through its top (ratatui#2872), and
    a default branch can be renamed (cli/cli `master` to `trunk`). It is
    said only when no landed commit is the PR's and the merge is in the time
    Landed holds whole: from `event_sync.complete_since_ms`, or from after
    the newest landing that is not mapped to its commits (the events go
    back 90 days, the mapped landings 30), to a minute
    before the older of the two last good reads (events, landings)
    (`PrLanding::covers`). Else it is `not_landed`, not known. No column.
112. The force pushes (schema step 111).
    ```sql
    CREATE INDEX events_force_pushes ON events (repo_db_id, git_ref, occurred_at_ms)
      WHERE kind = 'force_push';
    ```
    - `REWRITES_SQL` (when each default branch was last rewritten)
      reads this index alone. By `events_landings` it read each push of 90
      days: 10 to 20 ms, for each repo of a round and each landed read.
    - `ALL_REVERTS_SQL` starts from the revert targets (`CROSS JOIN`). SQLite
      keeps no statistics of an empty table, and started from every event.
113. Deleted runs (schema step 112).
    ```sql
    ALTER TABLE workflow_runs ADD COLUMN jobs_gone_attempt INTEGER
      CHECK (jobs_gone_attempt IS NULL OR jobs_gone_attempt >= 1);
    ```
    The attempt whose jobs GitHub answered with 404. It is not asked again;
    a newer attempt is. Before, 20 deleted runs cost 20 requests in each
    sync, and hid the older runs from the read.
114. A release older than the reach keeps its place (schema step 113).
    - A release published before the reach (31 days) keeps the `base_seq`
      it was given in it. One with none, whose commit is on the stored
      chain, gets that commit's number. Else it stays NULL, not known, and
      Git Console pays no compare for it: it holds no commit that landed in the
      reach, but it can hold an older stored landing. Before, each was
      stored as 0, "holds no chain commit", and such a landing was shown
      in the next release or as not released.
    - `NotKnown::Unplaced` names only a release that can hold a commit of
      the reach: one published before it does not make "what waits to
      ship" not known.
    - The step sets the 0s of releases from before the reach to NULL. It
      changes data only:
    ```sql
    UPDATE release_tags SET base_seq = NULL
      WHERE base_seq = 0
        AND at_ms < (SELECT s.tags_success_ms - 2678400000 FROM landed_sync s
                     WHERE s.repo_db_id = release_tags.repo_db_id);
    ```
115. The tie of a PR's author to the repo (schema step 114).
    ```sql
    ALTER TABLE pull_requests ADD COLUMN author_association TEXT
      CHECK (author_association <> '');
    ALTER TABLE landed_commits ADD COLUMN pr_author_association TEXT
      CHECK (pr_author_association IS NULL
             OR (pr_author_association <> '' AND pr_title IS NOT NULL));
    ```
    GitHub's `authorAssociation` of that PR, verbatim. The comments in
    `conversation_json` and the reviews in `reviews_json` and
    `opinions_json` hold theirs as `tie`. NULL or no key: not known (every
    row stored before this step), never "trusted". It belongs to the PR,
    not to the login: a login can go to another person. It is as old as
    the row: a person who left the repo keeps the old tie until the next
    read.
    - A later sync does not read stored landings again. So the read of
      merged PRs' sizes (rule 56) also gives the tie, and asks for landings
      in reach with a title and a size but no tie: at most 100 per repo and
      sync, newest first. A PR that GitHub did not find is not asked again.
116. The release a landing had when its chain row went (schema step 115).
    - The stored chain and the list of releases go back about 30 days, and
      a landing stays for 90. `kept_releases` holds the first release of
      each landing that a release ships, and its first stable one beside a
      prerelease. Each good read of releases writes it, in its own
      transaction, before the old chain rows go.
    - It is read only when the live rule does not know the release
      (`Place::read`, the one read of a landing's place): the chain or the
      list does not reach the landing any more, or an older release lost
      its place when more history came below the chain (69 landings of
      zed-industries/zed after a first run). A later release is never the
      first one, and the older ones were known not to hold it.
    - A read of releases ends it when the release is at another commit
      now, moves, or is not in a list that must hold it (deleted). A
      release older than a cut list stays. A prerelease that became the
      release takes the new mark.
    - A landing that is not released, or was reverted before a release,
      has no row: "not yet" is true only at its read. Past the reach it
      is not known.
    - `reverted_by` is the commit that reverts it: a chain commit with no
      landing goes with the chain. `revert_known` 0: a message was not
      read, so whether one does is not known. A revert that landed before
      the release was published leaves the release not known.
    - While a rewrite of the default branch is stored (rule 90), a
      landing from before it does not read its row.
    ```sql
    CREATE TABLE IF NOT EXISTS kept_releases (
      repo_db_id INTEGER NOT NULL,
      oid        TEXT NOT NULL,
      name       TEXT NOT NULL CHECK (name <> ''),
      commit_oid TEXT NOT NULL CHECK (length(commit_oid) IN (40, 64)),
      at_ms      INTEGER NOT NULL,
      prerelease INTEGER NOT NULL CHECK (prerelease IN (0, 1)),
      published  INTEGER NOT NULL CHECK (published IN (0, 1)),  -- 0: a plain tag's commit time
      stable_name TEXT CHECK (stable_name IS NULL OR (stable_name <> '' AND prerelease = 1)),
      stable_oid TEXT CHECK ((stable_oid IS NULL) = (stable_name IS NULL)
                             AND (stable_oid IS NULL OR length(stable_oid) IN (40, 64))),
      stable_ms  INTEGER CHECK ((stable_ms IS NULL) = (stable_name IS NULL)),
      revert_known INTEGER NOT NULL CHECK (revert_known IN (0, 1)),
      reverted_by TEXT CHECK (reverted_by IS NULL
                              OR (revert_known = 1 AND length(reverted_by) IN (40, 64))),
      PRIMARY KEY (repo_db_id, oid),
      FOREIGN KEY (repo_db_id, oid) REFERENCES landed_commits ON DELETE CASCADE
    ) STRICT, WITHOUT ROWID;
    ```

117. A revert that names a PR, or has only a title (schema step 116).
    - A squash keeps what the repo's settings say: the commit's own "This
      reverts commit", the PR's "Reverts owner/repo#12", or only the title.
      In 57 popular repos (October to December 2026), 234 reverts named a
      whole ID, 49 only a PR, and 109 had only a title. Before, the second
      kind was not known (49 of 160 changes of sveltejs/svelte), and the
      third read as "reverts nothing": a change that was taken back showed
      as released.
    - Which commit: a named PR is asked for its merge commit. A title that
      starts with "Revert" is asked for the text of the PR that the revert
      itself merged, which is read as a message is (rule 23). When that
      names nothing, `Revert "X (#12)"` and a list item ("- Reverts #12.")
      name a PR only if that PR's commit has the title X.
    - The PR counts only when it is one commit of the default branch for
      sure: merged into it, before the revert, in this repo; GitHub names
      no other PR for the commit; and it did not land as several commits
      (a rebase), of which GitHub names only the last. Else the row is not
      known. `Revert "X"` of which neither the PR nor the number is found
      is not known too. Another title ("Revert to the old parser") reverts
      nothing, unless its PR names a commit or a PR.
    - An answer that fails stores nothing: the row stays 0, and the next
      sync asks again. It fails no sync. A session asks once for a commit.
    - The step changes no table. It sets the chain's 2 back to 0, and also
      a row that says "reverts nothing" under a title that starts with
      "revert", so that the next syncs read them again (one page of
      history each, rule 90). Until then, the changes below them are not
      known. A chain row that becomes known gives its link to its landing.

118. How long a repo keeps CI history at least (schema step 117).
    - GitHub tells the setting only to who can administer Actions or
      belongs to the repo (rule 25). In another public repo only one day
      was sure, so each commit with no checks read "unknown" after a day:
      126 of 139 landings of ghostty-org/ghostty in 30 days, all 164 of
      tmux/tmux (January 2027).
    - Where the setting cannot be read, the sync asks for one workflow run
      created more than 89 days ago, and if there is none, more than 31
      (`/repos/{o}/{r}/actions/runs?created=<DAY&per_page=1`). GitHub
      deletes what is older than the retention, so a run of that age
      proves that younger history is still there. Of 26 popular public
      repos, all had such a run.
    - `repos.ci_kept_days` holds the age that was proved, 89 or 31; NULL:
      nothing proved (a new repo, or one with no Actions). Then one day is
      sure, as before. The schema refuses it next to a known setting.
      `ci::Retention::days` is the one rule: the setting, else this, else
      one day.
    - It is a floor, not the setting. A stored time stands past it, as
      with an unread setting (`CiTiming::kept`).
    - It is asked with the setting, once a day per repo: 1 to 3 small
      requests. The run's own time is compared, so a host that ignores the
      filter proves nothing. A failed request changes nothing, and the
      next sync asks again.
    - The step makes each repo with no known setting due, so the next sync
      asks at once.

119. Merges that GitHub sends no event for (schema step 118).
    - GitHub's activity feed leaves out some merges. In January 2027 that
      was 2 of 963 landings of home-assistant/core and 1 of 263 of
      NixOS/nixpkgs in 30 days. The commit was on the stored chain with no
      landing: it was missing from `landed`, and a followed PR never
      showed the CI on main or its release.
    - Found by: a mapped event names it as `before`, so the branch held it
      then; no stored event has it as `after`; and a landing is below it
      on the chain. Those commits down to that landing are asked for, at
      most 24 in a sync (`LandedWork::missed`).
    - Who says so: their PRs. GitHub's own link from the commit comes
      first, then a search for the PRs merged between the two landings, as
      GitHub can leave out that link (#506). When the commit is the PR's
      merge commit, the PR's `mergedAt` and `mergedBy` become an event of
      the kind `pr_merge`, with the key `activity:merge-<repo>-<commit>`,
      and its landing. The commits of a rebase below it go to the same
      event. The time is never later than the event above, which found the
      commit on the branch.
    - A commit that no PR names stays with no landing: who pushed it, and
      when, is not known. One of the two of home-assistant/core is such a
      commit: GitHub made the merge of its PR twice and names the second.
    - Asked 10 minutes after the event above at the earliest, as an event
      can come late, and once more a day later
      (`main_chain.missed_asked_ms`). A read that fails stores nothing, and
      the next sync asks again.
    - When GitHub's own event comes later, it takes the landings, and the
      event from the PR is removed.

120. A failed rollup whose checks are not read by name (schema step 119).
    - GitHub counts a cancelled check as failed, so a failed rollup alone
      does not say that CI failed. The names tell it, and a sync reads
      them for 20 commits per repo (rule 65). In a busy repo that left
      most failed landings "not known": 391 of 502 in
      home-assistant/core, 174 of 304 in microsoft/playwright (January
      2027).
    - GitHub also counts the checks by state, for 100 commits in one
      request of 1 point. `landed_commits.rollup_counted` holds what the
      counts say: `failed` (a check failed, none was cancelled),
      `cancelled` (the reverse) or `unclear` (both, or neither). GitHub
      counts an older run of a check too, so with both only the names
      tell which run is the newest.
    - It counts only while no names are stored: the schema refuses it
      next to `rollup_failed`. `failed` makes the CI of the landing
      `fail`, but not while an Actions run on it goes on, which can be
      the re-run of what failed. `cancelled` reads as a list of cancelled
      checks. `unclear` stays "not known" (`Checks::of`, `ci_with`, and
      `failed_ci` in SQL).
    - Read for each failed rollup of a sync whose names the sync did not
      read, then for stored ones with neither, at most 300 in a sync
      (`LandedWork::counts_due`), also while the GraphQL budget is low.
    - As the names, a count holds for the read it came with. A later read
      with no count keeps `failed` with its state and its time, and drops
      the other two.
    - The names of the newest 10 `unclear` landings are due before the
      others.
    - A failure with no name says nothing of the branch later: no red
      streak, and a followed PR reads "main CI failed" and is not off
      track (`LandedRow::names_not_read`).
121. Landings of a PR that GitHub does not call merged (schema step
    120, data only).
    - Some projects land a PR by a push of its commits and then close it:
      pytorch/pytorch, curl/curl, apache/spark, openssl/openssl and
      nodejs/node. GitHub links no PR to these commits. Each was stored
      as `none`, a direct push that skipped review: all 451 landings of
      curl/curl in 30 days, and all 381 of apache/spark (January 2027).
    - A commit with no merged PR is read for numbers: what it says it
      closes (`Closes #12`, `Close GH-12`) and links to a PR of its repo
      (`PR-URL: …/pull/12`). That is only what to ask for. Two facts of
      GitHub's make the link: the PR's close event names this commit, or
      the PR holds a commit with this headline or has it as its title
      (`closed_prs`).
    - A commit that names a PR which did not merge, with neither fact, is
      `unknown`, never `none`.
    - GitHub closes the PR seconds after the push. So each sync asks
      again for landings of the last hour that are `unknown`, at most 24
      (`LandedWork::links_due`). A link that is known stays.
    - The size of such a PR is read once it is closed.
    - The PR itself stays `closed`: GitHub did not merge it.
    - The step deletes the `done` mark of each event with a `none`
      commit, as step 63 did. The next landed sync maps it again, once.
122. The first release of a merged PR that Landed does not hold (schema
    step 121).
    - Landed holds 30 days of the repos in your world. For an older PR,
      or one of another repo, nothing said which release has it.
    - GitHub has no field for it. `first_release` reads the releases
      back to a day before the merge (at most 500, or 1,000 tags of a repo
      without releases) and asks for 25 of them in one query whether each
      holds the merge commit (`compare`, 1 point), oldest first, at most
      100. Ancestry decides, never a date or a version.
    - `pr_first_release` holds one row per PR, for its merge commit: a row
      for another merge commit is not read. `released` names the release,
      and `pre_tag` the prerelease before it. `tag_is_pre`: the repo has
      only ever published prereleases, by the whole list (#904).
    - `not_yet` needs the whole answer: each release after the merge asked,
      no tag gone, no newer plain tag (#1016), and the default branch or a
      prerelease holds the commit. Else `not_known`. A merge into another
      branch can ship as another commit.
    - A release keeps the commits it holds, so `released` is final. The
      other answers are asked again after 15 minutes
      (`first_release::FRESH_MS`). A read that fails stores nothing.
    - Read when the PR opens in the TUI, in the background, and by
      `pr status --sync`. A landing in the cache comes first: then it is
      neither asked nor read.
    - It says nothing of CI on the default branch or of a later revert:
      the standing is `released`, unknown `revert_not_known`.

## Tests the implementation must have

- Upsert of an unchanged title does not rewrite the FTS row; a changed title does.
- A write of facts or of an older PR does not write the body; a newer
  body replaces it, and search finds the new text only. A cache from
  before step 58 upgrades with the same PR views, search hits and list
  rows. The list reads work without `pr_bodies`. A deleted PR or repo
  takes its bodies and search terms (rule 58). A migration that waited
  for another one's lock runs no step again.
- A detail keeps the CI state of its checks; a sync that sees the same
  state does not change it. Changed facts invalidate a detail, and an
  active selected preview also refreshes after 30 seconds (rule 61).
- A world sync stores each `[changes] repos` name GitHub did not find
  with the lookup's time; a later find and a name the config drops
  remove it; a lookup that failed another way (the network) adds no row
  and keeps a stored one; the read leaves out a name that finds a
  stored repo now; a later run without `--sync` reads the time (rule
  61).
- A partial section fetch never removes members.
- Retention keeps a PR that is in a section or was opened recently.
- A PR that merges and leaves its section reads merged in the row, the
  search, the preview and `pr status` after one state read; a failure, a
  rate limit, a hidden, a gone and a reopened PR each behave (also one
  closed and opened again outside every section), two processes share
  the read, and no older fetch turns it back (rule 88).
- The viewer's unsent review is stored with the detail; a newer read
  that did not ask stores "not known", never "none"; a detail from
  before step 93 does not know it (rule 93).
- A re-run keeps attempt 1's start, end and conclusion as Git Console first saw
  them; a run first seen at attempt 2, or with no attempt from the host,
  does not know attempt 1; a cancelled attempt 1 says so; a resync keeps
  the first-seen values; step 98's upgrade keeps them (rule 98).
- The change log stores each fact once, two passes at once included; a
  push to an approved PR is no new approval; a merge is one event, once
  its time is known; a change back after a pass that did not find it
  begins with a silent baseline (rule 100).
- A later rollup that names a failed check as passed puts the change on
  track and ends Health's streak there, with the row and Health agreeing;
  one that leaves it out stays not known, and so does one where only a
  push run of the same workflow passed, or where the failed check of a
  group was skipped; the landings after each red are due until one
  clears it, a rollup read with a new state makes them due again, and a
  read of a rollup that still passed keeps the list (rule 104).
- Shipped's census is stored whole and replaced whole; a merged PR stays
  merged; a merged PR of a repo with no landed sync is "release not
  known"; the prune keeps its repos; a failed read keeps it (rule 101).
- A quiet repo stores its branch and its tip's commit time from one
  read, reads it no more within a day, and a day later reads it again
  and stores a renamed branch; a failed read keeps the row and records
  the error; a sync that reads the history clears the time; the board
  lists the branch as not known with the time, never green; a failed
  sync or a read older than 2 days hides the time on the board and in
  Landed; the schema refuses a tip time without its branch or its read
  time (rule 105).
- Two account directories never see each other's rows.
- DB, WAL and SHM files are 0600 on Unix.
- Every exported ID round-trips through the parser.
- An older response does not overwrite newer data.
- A record without details keeps old details and their age; never-fetched
  details read as unknown.
- A rejected record rolls back the whole fetch.
- An earlier-started fetch written later never overwrites newer details.
- An outdated fetch changes no membership; a failure keeps data and age.
- A landed PR's size stays with its PR, goes with a new PR link, and is
  read once; a failed size read keeps the landings (rule 56).
- A release merged back from its own line is placed at the newest chain
  commit it holds, and only when a compare proves it; a cache from
  before step 59 places its 0s again and keeps every other placement
  (rule 20).
- A release keeps its place when it gets older than the reach; a cache
  from before step 113 has no place for such a release, and keeps every
  other one (rule 114).
- A push's PR read is stored at the PR's head then; a push shows it
  only at its own head, else as a later size; a failed read stores no
  PR and backs off, with a strike only for a push that failed alone; a
  PR first found on a branch revives its failed pushes; an unchanged read tells no feed; removing an event
  removes its read (rule 57).
- Opening a 2,000-PR cache and listing 50 rows: median 2.75 ms (measured
  2026-09-24, M3 Pro); the test asserts under 10 ms.
