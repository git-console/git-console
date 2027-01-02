//! Cache schema and migrations (spec: `docs/specs/cache-schema.md`).
//!
//! `PRAGMA user_version` counts applied steps. Steps only append. A cache is
//! rebuildable, so a breaking change bumps `CACHE_VERSION` instead, and the
//! file is deleted and created again (ADR 0010).

use rusqlite::{Connection, TransactionBehavior};

use crate::{Error, Result};

/// Bump for a change that old rows cannot survive. Opening a cache with a
/// different version deletes it.
pub const CACHE_VERSION: &str = "1";

/// The full-text indexes (NEX-32). They carry no planner statistics, and
/// a prune rewrites them (`cache::forget_index_statistics`, `write::prune`).
pub const SEARCH_INDEXES: &[&str] = &[
    "pr_fts",
    "pr_trigram",
    "comment_fts",
    "comment_trigram",
    "landed_fts",
    "landed_trigram",
    "pr_commit_fts",
    "pr_commit_trigram",
    "issue_fts",
    "issue_trigram",
    "issue_comment_fts",
    "issue_comment_trigram",
];

pub const STEPS: &[&str] = &[
    r#"
CREATE TABLE meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE repos (
  repo_db_id    INTEGER PRIMARY KEY CHECK (repo_db_id > 0),
  node_id       TEXT NOT NULL UNIQUE CHECK (node_id <> ''),
  full_name     TEXT NOT NULL CHECK (full_name LIKE '%_/_%'),
  is_private    INTEGER NOT NULL CHECK (is_private IN (0, 1)),
  fetched_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE repo_names (
  full_name     TEXT NOT NULL COLLATE NOCASE,
  repo_db_id    INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  first_seen_ms INTEGER NOT NULL,
  last_seen_ms  INTEGER NOT NULL,
  PRIMARY KEY (full_name, repo_db_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX repo_names_repo ON repo_names (repo_db_id);

CREATE TABLE pull_requests (
  pk                   INTEGER PRIMARY KEY,
  repo_db_id           INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  number               INTEGER NOT NULL CHECK (number > 0),
  node_id              TEXT NOT NULL UNIQUE CHECK (node_id <> ''),
  title                TEXT NOT NULL,
  body                 TEXT NOT NULL DEFAULT '',
  author_login         TEXT,
  author_is_bot        INTEGER NOT NULL DEFAULT 0 CHECK (author_is_bot IN (0, 1)),
  state                TEXT NOT NULL CHECK (state IN ('open', 'closed', 'merged')),
  is_draft             INTEGER NOT NULL CHECK (is_draft IN (0, 1)),
  labels_json          TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(labels_json) AND json_type(labels_json) = 'array'),
  review_decision      TEXT CHECK (review_decision IN ('approved', 'changes_requested', 'review_required')),
  ci_state             TEXT CHECK (ci_state IN ('success', 'failure', 'pending', 'error', 'expected')),
  head_sha             TEXT,
  comments_count       INTEGER NOT NULL DEFAULT 0 CHECK (comments_count >= 0),
  created_at_ms        INTEGER NOT NULL,
  updated_at_ms        INTEGER NOT NULL,
  host_updated_at      TEXT NOT NULL,
  fetched_at_ms        INTEGER NOT NULL,
  detail_fetched_at_ms INTEGER,
  last_opened_ms       INTEGER,
  UNIQUE (repo_db_id, number),
  -- Review and CI values exist only together with the time they were fetched.
  CHECK (detail_fetched_at_ms IS NOT NULL
         OR (review_decision IS NULL AND ci_state IS NULL AND head_sha IS NULL))
) STRICT;
CREATE INDEX pr_updated ON pull_requests (updated_at_ms);

CREATE TABLE section_members (
  section_key   TEXT NOT NULL CHECK (section_key <> ''),
  pr_pk         INTEGER NOT NULL REFERENCES pull_requests (pk) ON DELETE CASCADE,
  first_seen_ms INTEGER NOT NULL,
  last_seen_ms  INTEGER NOT NULL CHECK (last_seen_ms >= first_seen_ms),
  PRIMARY KEY (section_key, pr_pk)
) STRICT, WITHOUT ROWID;
CREATE INDEX section_members_pr ON section_members (pr_pk);

CREATE TABLE sync_state (
  scope              TEXT PRIMARY KEY,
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

CREATE VIRTUAL TABLE pr_fts USING fts5 (
  title, body,
  content = 'pull_requests', content_rowid = 'pk',
  tokenize = "unicode61 remove_diacritics 2 tokenchars '-_'",
  prefix = '2 3'
);
CREATE TRIGGER pr_ai AFTER INSERT ON pull_requests BEGIN
  INSERT INTO pr_fts (rowid, title, body) VALUES (new.pk, new.title, new.body);
END;
CREATE TRIGGER pr_ad AFTER DELETE ON pull_requests BEGIN
  INSERT INTO pr_fts (pr_fts, rowid, title, body) VALUES ('delete', old.pk, old.title, old.body);
END;
CREATE TRIGGER pr_au AFTER UPDATE OF title, body ON pull_requests
  WHEN old.title IS NOT new.title OR old.body IS NOT new.body BEGIN
  INSERT INTO pr_fts (pr_fts, rowid, title, body) VALUES ('delete', old.pk, old.title, old.body);
  INSERT INTO pr_fts (rowid, title, body) VALUES (new.pk, new.title, new.body);
END;
"#,
    // Step 2 (NEX-25): per-section freshness. `last_synced_at_ms` is the start
    // of the last successful fetch; `last_attempt_at_ms` the start of the
    // last attempt, successful or not.
    r#"
ALTER TABLE sync_state ADD COLUMN last_attempt_at_ms INTEGER;
ALTER TABLE sync_state ADD COLUMN last_complete INTEGER CHECK (last_complete IN (0, 1));
ALTER TABLE sync_state ADD COLUMN last_total INTEGER CHECK (last_total >= 0);
ALTER TABLE sync_state ADD COLUMN last_error_code TEXT;
"#,
    // Step 3 (NEX-26): a PR's checks, reviews and review threads. One detail
    // fetch replaces them as a whole; `pr_detail_state` says when, and how
    // many the host reported (lists can be cut).
    r#"
CREATE TABLE pr_detail_state (
  pr_pk           INTEGER PRIMARY KEY REFERENCES pull_requests (pk) ON DELETE CASCADE,
  fetched_at_ms   INTEGER NOT NULL,
  checks_total    INTEGER NOT NULL CHECK (checks_total >= 0),
  threads_total   INTEGER NOT NULL CHECK (threads_total >= 0),
  requested_total INTEGER NOT NULL CHECK (requested_total >= 0),
  requested_json  TEXT NOT NULL CHECK (json_valid(requested_json) AND json_type(requested_json) = 'array'),
  reviews_json    TEXT NOT NULL CHECK (json_valid(reviews_json) AND json_type(reviews_json) = 'array')
) STRICT;

CREATE TABLE pr_checks (
  pr_pk           INTEGER NOT NULL REFERENCES pull_requests (pk) ON DELETE CASCADE,
  check_key       TEXT NOT NULL CHECK (check_key LIKE 'run:_%' OR check_key LIKE 'status:_%'),
  kind            TEXT NOT NULL CHECK (kind IN ('run', 'status')),
  name            TEXT NOT NULL,
  workflow        TEXT,
  status          TEXT,
  conclusion      TEXT,
  started_at_ms   INTEGER,
  completed_at_ms INTEGER,
  url             TEXT,
  PRIMARY KEY (pr_pk, check_key)
) STRICT, WITHOUT ROWID;

CREATE TABLE review_threads (
  thread_node_id TEXT PRIMARY KEY CHECK (thread_node_id <> ''),
  pr_pk          INTEGER NOT NULL REFERENCES pull_requests (pk) ON DELETE CASCADE,
  path           TEXT NOT NULL,
  line           INTEGER CHECK (line > 0),
  original_line  INTEGER CHECK (original_line > 0),
  start_line     INTEGER CHECK (start_line > 0),
  diff_side      TEXT,
  is_resolved    INTEGER NOT NULL CHECK (is_resolved IN (0, 1)),
  is_outdated    INTEGER NOT NULL CHECK (is_outdated IN (0, 1)),
  comments_total INTEGER NOT NULL CHECK (comments_total >= 0)
) STRICT;
CREATE INDEX review_threads_pr ON review_threads (pr_pk);

CREATE TABLE review_comments (
  comment_db_id  INTEGER PRIMARY KEY CHECK (comment_db_id > 0),
  thread_node_id TEXT NOT NULL REFERENCES review_threads (thread_node_id) ON DELETE CASCADE,
  author_login   TEXT,
  author_is_bot  INTEGER NOT NULL CHECK (author_is_bot IN (0, 1)),
  body           TEXT NOT NULL,
  created_at_ms  INTEGER NOT NULL,
  diff_hunk      TEXT NOT NULL
) STRICT;
CREATE INDEX review_comments_thread ON review_comments (thread_node_id);
"#,
    // Step 4 (NEX-38): the viewer's latest review, fetched with the other
    // details. `my_review_known` is 0 on rows written before this step:
    // "unknown", never "not reviewed". `review_changes` holds what changed
    // between that review's commit and the head, per pair of commits.
    r#"
ALTER TABLE pull_requests ADD COLUMN my_review_known INTEGER NOT NULL DEFAULT 0
  CHECK (my_review_known IN (0, 1) AND (my_review_known = 0 OR detail_fetched_at_ms IS NOT NULL));
ALTER TABLE pull_requests ADD COLUMN my_review_oid TEXT
  CHECK (my_review_oid IS NULL OR (my_review_known = 1 AND length(my_review_oid) >= 40));
ALTER TABLE pull_requests ADD COLUMN my_review_at_ms INTEGER
  CHECK ((my_review_at_ms IS NULL) = (my_review_oid IS NULL));

CREATE TABLE review_changes (
  pr_pk          INTEGER PRIMARY KEY REFERENCES pull_requests (pk) ON DELETE CASCADE,
  reviewed_oid   TEXT NOT NULL CHECK (length(reviewed_oid) >= 40),
  reviewed_at_ms INTEGER NOT NULL,
  head_oid       TEXT NOT NULL CHECK (length(head_oid) >= 40),
  fetched_at_ms  INTEGER NOT NULL,
  commits_json   TEXT CHECK (commits_json IS NULL OR (json_valid(commits_json) AND json_type(commits_json) = 'array')),
  force_pushes   INTEGER NOT NULL CHECK (force_pushes >= 0),
  reviewed_found INTEGER NOT NULL CHECK (reviewed_found IN (0, 1)),
  files_json     TEXT NOT NULL CHECK (json_valid(files_json) AND json_type(files_json) = 'array'),
  files_complete INTEGER NOT NULL CHECK (files_complete IN (0, 1)),
  CHECK (reviewed_found = 1 OR files_json = '[]')
) STRICT;
"#,
    // Step 5 (NEX-29): a PR's files and patches for one head and base.
    // One fetch replaces the whole set; no row means "never fetched".
    r#"
CREATE TABLE pr_diffs (
  pr_pk         INTEGER PRIMARY KEY REFERENCES pull_requests (pk) ON DELETE CASCADE,
  head_oid      TEXT NOT NULL CHECK (length(head_oid) >= 7),
  base_oid      TEXT NOT NULL CHECK (length(base_oid) >= 7),
  files_total   INTEGER NOT NULL CHECK (files_total >= 0),
  fetched_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE pr_diff_files (
  pr_pk         INTEGER NOT NULL REFERENCES pr_diffs (pr_pk) ON DELETE CASCADE,
  position      INTEGER NOT NULL CHECK (position >= 0),
  path          TEXT NOT NULL CHECK (path <> ''),
  previous_path TEXT CHECK (previous_path IS NULL OR previous_path <> ''),
  status        TEXT NOT NULL CHECK (status <> ''),
  additions     INTEGER NOT NULL CHECK (additions >= 0),
  deletions     INTEGER NOT NULL CHECK (deletions >= 0),
  patch         TEXT,
  PRIMARY KEY (pr_pk, position)
) STRICT, WITHOUT ROWID;
"#,
    // Step 6 (NEX-48): events of the repos in my world, and where each
    // repo's event history stands. Events never change once stored.
    r#"
CREATE TABLE events (
  event_key      TEXT PRIMARY KEY CHECK (event_key LIKE 'activity:_%'),
  repo_db_id     INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  kind           TEXT NOT NULL CHECK (kind <> ''),
  git_ref        TEXT NOT NULL,
  before_oid     TEXT CHECK (before_oid IS NULL OR length(before_oid) >= 40),
  after_oid      TEXT CHECK (after_oid IS NULL OR length(after_oid) >= 40),
  actor_login    TEXT,
  actor_db_id    INTEGER CHECK (actor_db_id IS NULL OR actor_db_id > 0),
  occurred_at    TEXT NOT NULL CHECK (occurred_at <> ''),
  occurred_at_ms INTEGER NOT NULL,
  fetched_at_ms  INTEGER NOT NULL
) STRICT;
CREATE INDEX events_repo_time ON events (repo_db_id, occurred_at_ms);
CREATE INDEX events_time ON events (occurred_at_ms);

CREATE TABLE event_sync (
  repo_db_id        INTEGER PRIMARY KEY REFERENCES repos ON DELETE CASCADE,
  etag              TEXT,
  newest_key        TEXT,
  complete_since_ms INTEGER,
  last_attempt_ms   INTEGER NOT NULL,
  last_success_ms   INTEGER,
  last_error        TEXT,
  CHECK (last_success_ms IS NULL OR last_success_ms <= last_attempt_ms)
) STRICT;
"#,
    // Step 7 (NEX-60): when each repo was last in my world, so a repo
    // stays for a while after its last PR leaves my sections.
    r#"
CREATE TABLE world (
  repo_db_id       INTEGER PRIMARY KEY REFERENCES repos ON DELETE CASCADE,
  last_in_world_ms INTEGER NOT NULL
) STRICT;

-- The base branch a PR targets, with the other details, and the one a
-- stored diff was made against: a retargeted PR's diff is stale.
ALTER TABLE pull_requests ADD COLUMN base_ref TEXT
  CHECK (base_ref IS NULL OR (base_ref <> '' AND detail_fetched_at_ms IS NOT NULL));
ALTER TABLE pr_diffs ADD COLUMN base_ref TEXT CHECK (base_ref IS NULL OR base_ref <> '');
"#,
    // Step 8 (NEX-50): what landed on each default branch, the PR of each
    // landed commit, and the Actions runs on those commits.
    r#"
CREATE TABLE landed_sync (
  repo_db_id             INTEGER PRIMARY KEY REFERENCES repos ON DELETE CASCADE,
  branch                 TEXT CHECK (branch IS NULL OR branch <> ''),
  push_etag              TEXT,
  queue_etag             TEXT,
  push_since_ms          INTEGER,
  queue_since_ms         INTEGER,
  last_attempt_ms        INTEGER NOT NULL,
  last_success_ms        INTEGER,
  last_error             TEXT,
  CHECK (last_success_ms IS NULL OR last_success_ms <= last_attempt_ms)
) STRICT;

CREATE TABLE landed_events (
  event_key TEXT PRIMARY KEY REFERENCES events ON DELETE CASCADE,
  state     TEXT NOT NULL CHECK (state IN ('done', 'gone', 'unreached'))
) STRICT;

CREATE TABLE landed_commits (
  repo_db_id   INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  oid          TEXT NOT NULL CHECK (length(oid) IN (40, 64)),
  event_key    TEXT NOT NULL REFERENCES events ON DELETE CASCADE,
  position     INTEGER NOT NULL CHECK (position >= 0),
  headline     TEXT NOT NULL,
  author_login TEXT,
  pr_state     TEXT NOT NULL CHECK (pr_state IN ('pr', 'none', 'unknown')),
  pr_number    INTEGER CHECK (pr_number IS NULL OR pr_number > 0),
  CHECK ((pr_state = 'pr') = (pr_number IS NOT NULL)),
  PRIMARY KEY (repo_db_id, oid)
) STRICT;
CREATE INDEX landed_by_event ON landed_commits (event_key);

CREATE TABLE workflow_runs (
  run_id        INTEGER PRIMARY KEY CHECK (run_id > 0),
  repo_db_id    INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  workflow_id   INTEGER NOT NULL CHECK (workflow_id > 0),
  name          TEXT NOT NULL,
  event         TEXT NOT NULL CHECK (event IN ('push', 'merge_group')),
  head_sha      TEXT NOT NULL CHECK (length(head_sha) IN (40, 64)),
  status        TEXT NOT NULL CHECK (status <> ''),
  conclusion    TEXT CHECK (conclusion IS NULL OR conclusion <> ''),
  attempt       INTEGER NOT NULL CHECK (attempt >= 1),
  created_at_ms INTEGER NOT NULL,
  fetched_at_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX runs_by_commit ON workflow_runs (repo_db_id, head_sha);
"#,
    // Step 9 (NEX-66): an insertion sequence that is never reused, and an
    // ID per cache. "Since I last looked" and agent cursors use both: a
    // rowid can be reused after a delete and restarts in a rebuilt cache.
    // Existing rows keep their rowid as their sequence, so looks saved
    // before stay valid.
    r#"
ALTER TABLE events ADD COLUMN seq INTEGER CHECK (seq IS NULL OR seq > 0);
UPDATE events SET seq = rowid;
CREATE UNIQUE INDEX events_seq ON events (seq);
CREATE TRIGGER events_seq_required BEFORE INSERT ON events WHEN NEW.seq IS NULL
BEGIN
  SELECT RAISE(ABORT, 'events.seq is required');
END;
INSERT INTO meta (key, value)
  VALUES ('event_seq', CAST((SELECT coalesce(max(rowid), 0) FROM events) AS TEXT))
  ON CONFLICT (key) DO UPDATE SET value = excluded.value;
INSERT INTO meta (key, value) VALUES ('cache_id', lower(hex(randomblob(16))))
  ON CONFLICT (key) DO NOTHING;
"#,
    // Step 10 (NEX-53): the head commit a detail snapshot was fetched for,
    // so checks of an older head are marked; and rules that ALTER TABLE
    // cannot add as CHECKs, as triggers.
    r#"
ALTER TABLE pr_detail_state ADD COLUMN head_oid TEXT
  CHECK (head_oid IS NULL OR length(head_oid) IN (40, 64));

CREATE TRIGGER pr_head_is_an_oid BEFORE INSERT ON pull_requests
  WHEN NEW.head_sha IS NOT NULL AND length(NEW.head_sha) NOT IN (40, 64)
BEGIN
  SELECT RAISE(ABORT, 'pull_requests.head_sha is not an object ID');
END;
CREATE TRIGGER pr_head_stays_an_oid BEFORE UPDATE OF head_sha ON pull_requests
  WHEN NEW.head_sha IS NOT NULL AND length(NEW.head_sha) NOT IN (40, 64)
BEGIN
  SELECT RAISE(ABORT, 'pull_requests.head_sha is not an object ID');
END;

CREATE TRIGGER sync_success_after_attempt BEFORE INSERT ON sync_state
  WHEN NEW.last_synced_at_ms > NEW.last_attempt_at_ms
BEGIN
  SELECT RAISE(ABORT, 'sync_state: a success after the last attempt');
END;
CREATE TRIGGER sync_success_stays_after_attempt BEFORE UPDATE ON sync_state
  WHEN NEW.last_synced_at_ms > NEW.last_attempt_at_ms
BEGIN
  SELECT RAISE(ABORT, 'sync_state: a success after the last attempt');
END;
"#,
    // Step 11 (NEX-65): the first release that holds each landed commit.
    // `main_chain` numbers the default branch's first-parent chain, older
    // is lower. `release_tags` is the last list of releases (or tags), with
    // the number of each one's merge base with the branch: a commit is in
    // a tag when its number is at or below that. 0: older than the chain.
    r#"
CREATE TABLE main_chain (
  repo_db_id INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  oid        TEXT NOT NULL CHECK (length(oid) IN (40, 64)),
  seq        INTEGER NOT NULL CHECK (seq > 0),
  PRIMARY KEY (repo_db_id, oid),
  UNIQUE (repo_db_id, seq)
) STRICT, WITHOUT ROWID;

CREATE TABLE release_tags (
  repo_db_id INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  name       TEXT NOT NULL CHECK (name <> ''),
  commit_oid TEXT NOT NULL CHECK (length(commit_oid) IN (40, 64)),
  at_ms      INTEGER NOT NULL,
  prerelease INTEGER NOT NULL CHECK (prerelease IN (0, 1)),
  moving     INTEGER NOT NULL CHECK (moving IN (0, 1)),
  base_seq   INTEGER CHECK (base_seq IS NULL OR (base_seq >= 0 AND moving = 0)),
  PRIMARY KEY (repo_db_id, name)
) STRICT, WITHOUT ROWID;

ALTER TABLE landed_sync ADD COLUMN tags_source TEXT
  CHECK (tags_source IS NULL OR tags_source IN ('releases', 'tags', 'none'));
ALTER TABLE landed_sync ADD COLUMN tags_complete_from_ms INTEGER
  CHECK (tags_complete_from_ms IS NULL OR tags_source IS NOT NULL);
ALTER TABLE landed_sync ADD COLUMN tags_attempt_ms INTEGER;
ALTER TABLE landed_sync ADD COLUMN tags_success_ms INTEGER
  CHECK (tags_success_ms IS NULL
         OR (tags_source IS NOT NULL AND tags_success_ms <= tags_attempt_ms));
ALTER TABLE landed_sync ADD COLUMN tags_error TEXT;
"#,
    // Step 12 (NEX-51): the merge commit a detail fetch got from the host.
    // `merge_known` is 0 on snapshots from before this step: not asked,
    // which is not "no merge commit".
    r#"
ALTER TABLE pr_detail_state ADD COLUMN merge_known INTEGER NOT NULL DEFAULT 0
  CHECK (merge_known IN (0, 1));
ALTER TABLE pr_detail_state ADD COLUMN merge_oid TEXT
  CHECK (merge_oid IS NULL OR (merge_known = 1 AND length(merge_oid) IN (40, 64)));
"#,
    // Step 13 (NEX-72): each diff file's blob at the head, and the blobs
    // read for syntax colour. A blob's content never changes, so a row is
    // never updated; blobs no stored diff names are removed when a diff
    // is stored. `blob_oids_known` is 0 on diffs from before this step.
    r#"
ALTER TABLE pr_diffs ADD COLUMN blob_oids_known INTEGER NOT NULL DEFAULT 0
  CHECK (blob_oids_known IN (0, 1));
ALTER TABLE pr_diff_files ADD COLUMN blob_oid TEXT
  CHECK (blob_oid IS NULL
         OR (length(blob_oid) IN (40, 64) AND blob_oid NOT GLOB '*[^0-9a-f]*'));
CREATE INDEX pr_diff_files_blob ON pr_diff_files (blob_oid) WHERE blob_oid IS NOT NULL;

CREATE TABLE blobs (
  oid           TEXT PRIMARY KEY
                CHECK (length(oid) IN (40, 64) AND oid NOT GLOB '*[^0-9a-f]*'),
  kind          TEXT NOT NULL CHECK (kind IN ('text', 'binary', 'too_large')),
  text          TEXT CHECK ((kind = 'text') = (text IS NOT NULL)),
  fetched_at_ms INTEGER NOT NULL
) STRICT;
"#,
    // Step 14 (NEX-69): the commit a landed commit reverts, from its
    // message ("This reverts commit <oid>"), or its merged branch tip's.
    // `reverts_known` is 0 on rows from before this step: not read, which
    // is not "reverts nothing".
    r#"
ALTER TABLE landed_commits ADD COLUMN reverts_known INTEGER NOT NULL DEFAULT 0
  CHECK (reverts_known IN (0, 1));
ALTER TABLE landed_commits ADD COLUMN reverts_oid TEXT
  CHECK (reverts_oid IS NULL
         OR (reverts_known = 1 AND length(reverts_oid) IN (40, 64)
             AND reverts_oid NOT GLOB '*[^0-9a-f]*'));
CREATE INDEX landed_reverts ON landed_commits (repo_db_id, reverts_oid)
  WHERE reverts_oid IS NOT NULL;
"#,
    // Step 15 (NEX-63): PRs the last good fetch could not see, because an
    // organization keeps them from the token (SAML SSO, OAuth-app
    // restrictions): how many, why, and what to do. NULL: none hidden.
    r#"
ALTER TABLE sync_state ADD COLUMN hidden_count INTEGER
  CHECK (hidden_count IS NULL OR hidden_count > 0);
ALTER TABLE sync_state ADD COLUMN hidden_why TEXT
  CHECK ((hidden_count IS NULL) = (hidden_why IS NULL));
ALTER TABLE sync_state ADD COLUMN hidden_hint TEXT
  CHECK ((hidden_count IS NULL) = (hidden_hint IS NULL));
"#,
    // Step 16 (NEX-75): CI history expires. `ci_known` is 0 when the last
    // answer did not say (then no state); `ci_at_ms` is when the stored
    // state was last seen, kept when a later answer for the same head is
    // empty; `head_at_ms` is the head commit's date. `checks_at_ms` does
    // the same for the stored checks. A repo's retention is read once a
    // day; `ci_retention_days` NULL after a check: it could not be read.
    r#"
ALTER TABLE pull_requests ADD COLUMN ci_known INTEGER NOT NULL DEFAULT 1
  CHECK (ci_known IN (0, 1) AND (ci_known = 1 OR ci_state IS NULL));
ALTER TABLE pull_requests ADD COLUMN ci_at_ms INTEGER;
ALTER TABLE pull_requests ADD COLUMN head_at_ms INTEGER;
ALTER TABLE pr_detail_state ADD COLUMN checks_at_ms INTEGER;
ALTER TABLE repos ADD COLUMN ci_retention_days INTEGER
  CHECK (ci_retention_days IS NULL OR ci_retention_days BETWEEN 1 AND 400);
ALTER TABLE repos ADD COLUMN ci_retention_checked_ms INTEGER
  CHECK (ci_retention_checked_ms IS NOT NULL OR ci_retention_days IS NULL);
"#,
    // Step 17 (NEX-90): `review_known` is 0 when the last answer gave a
    // review decision gic cannot read; then there is no decision, which is
    // not "no review required".
    r#"
ALTER TABLE pull_requests ADD COLUMN review_known INTEGER NOT NULL DEFAULT 1
  CHECK (review_known IN (0, 1) AND (review_known = 1 OR review_decision IS NULL));
"#,
    // Step 18 (NEX-89): `pr_checks.event` tells runs apart, so the PR
    // view counts only the newest run of each check; `events_known` is 0
    // on checks stored before this step. `waiting_*` hold the workflows
    // that wait for a maintainer's approval on a head: read for
    // `waiting_head`, when GitHub's rollup was `waiting_rollup` ('none':
    // no rollup, 'unknown': not readable), at `waiting_at_ms`.
    // `waiting_count` NULL: the suites could not be counted.
    r#"
ALTER TABLE pr_checks ADD COLUMN event TEXT;
ALTER TABLE pr_detail_state ADD COLUMN events_known INTEGER NOT NULL DEFAULT 0
  CHECK (events_known IN (0, 1));
ALTER TABLE pull_requests ADD COLUMN waiting_head TEXT
  CHECK (waiting_head IS NULL OR length(waiting_head) IN (40, 64));
ALTER TABLE pull_requests ADD COLUMN waiting_count INTEGER
  CHECK (waiting_count IS NULL OR (waiting_head IS NOT NULL AND waiting_count >= 0));
ALTER TABLE pull_requests ADD COLUMN waiting_rollup TEXT
  CHECK ((waiting_rollup IS NULL) = (waiting_head IS NULL)
         AND (waiting_rollup IS NULL OR waiting_rollup IN
              ('success', 'failure', 'pending', 'error', 'expected', 'none', 'unknown')));
ALTER TABLE pull_requests ADD COLUMN waiting_at_ms INTEGER
  CHECK ((waiting_at_ms IS NULL) = (waiting_head IS NULL));
"#,
    // Step 19 (NEX-79): what the detail answer said about merging, as
    // JSON (`merge::MergeFacts`): the merge state, `mergeable`, the queue
    // entry and the base branch's rules. NULL: not asked (a snapshot from
    // before this step), which is not "nothing blocks".
    r#"
ALTER TABLE pr_detail_state ADD COLUMN merge_json TEXT
  CHECK (merge_json IS NULL OR (json_valid(merge_json) AND json_type(merge_json) = 'object'));
"#,
    // Step 20 (NEX-91): when a repo's runs lists were last read to the end
    // without an ETag. A re-run keeps its run ID and its place, so a 304
    // on page 1 hides it; while a stored run is failed or not finished,
    // the lists are read in full again after `landed::RERUN_EVERY`.
    r#"
ALTER TABLE landed_sync ADD COLUMN runs_full_ms INTEGER;
"#,
    // Step 21 (NEX-103): when the last successful sync of a section ended.
    // A big section's sync takes about 90 s; staleness counts from the
    // end, so healthy syncs never read STALE. The age shown stays the
    // start: when the host was asked.
    r#"
ALTER TABLE sync_state ADD COLUMN last_synced_end_ms INTEGER
  CHECK (last_synced_end_ms IS NULL
         OR (last_synced_at_ms IS NOT NULL AND last_synced_end_ms >= last_synced_at_ms));
"#,
    // Step 22 (NEX-83): the full-text index removes a deleted row's terms
    // at once (FTS5 `secure-delete`, kept in the index's config), and is
    // rebuilt once, so text deleted before this step leaves it too.
    r#"
INSERT INTO pr_fts (pr_fts, rank) VALUES ('secure-delete', 1);
INSERT INTO pr_fts (pr_fts) VALUES ('rebuild');
"#,
    // Step 23 (NEX-104): why the last read of a section's waiting
    // workflows failed; NULL after a good read. The stored counts stay
    // either way, so "passing" may miss a workflow that waits.
    r#"
ALTER TABLE sync_state ADD COLUMN waiting_error TEXT;
"#,
    // Step 24 (NEX-94): the host's `updatedAt` the detail fetch saw. A
    // PR whose list row is newer changed since: prefetch reads it again.
    // NULL for details stored before (they count as changed).
    r#"
ALTER TABLE pr_detail_state ADD COLUMN pr_updated_at_ms INTEGER;
"#,
    // Step 25 (NEX-32): search finds words and text inside words. The
    // word index splits on `-` and `_`, so `token` finds `refresh_token`;
    // a trigram index finds `token` in `accessToken`. One set of triggers
    // keeps both; both are rebuilt from the rows. FTS5 `secure-delete`
    // (step 22) is off again: it made a sync that changes 50 bodies in a
    // 10,000-PR cache take 0.5 s, 2 s with trigrams. A prune now rewrites
    // both indexes instead (`optimize`), so pruned text still leaves.
    r#"
DROP TRIGGER pr_ai; DROP TRIGGER pr_ad; DROP TRIGGER pr_au;
DROP TABLE pr_fts;
CREATE VIRTUAL TABLE pr_fts USING fts5 (
  title, body,
  content = 'pull_requests', content_rowid = 'pk',
  tokenize = "unicode61 remove_diacritics 2",
  prefix = '2 3'
);
CREATE VIRTUAL TABLE pr_trigram USING fts5 (
  title, body,
  content = 'pull_requests', content_rowid = 'pk',
  tokenize = "trigram remove_diacritics 1"
);
CREATE TRIGGER pr_ai AFTER INSERT ON pull_requests BEGIN
  INSERT INTO pr_fts (rowid, title, body) VALUES (new.pk, new.title, new.body);
  INSERT INTO pr_trigram (rowid, title, body) VALUES (new.pk, new.title, new.body);
END;
CREATE TRIGGER pr_ad AFTER DELETE ON pull_requests BEGIN
  INSERT INTO pr_fts (pr_fts, rowid, title, body) VALUES ('delete', old.pk, old.title, old.body);
  INSERT INTO pr_trigram (pr_trigram, rowid, title, body) VALUES ('delete', old.pk, old.title, old.body);
END;
CREATE TRIGGER pr_au AFTER UPDATE OF title, body ON pull_requests
  WHEN old.title IS NOT new.title OR old.body IS NOT new.body BEGIN
  INSERT INTO pr_fts (pr_fts, rowid, title, body) VALUES ('delete', old.pk, old.title, old.body);
  INSERT INTO pr_fts (rowid, title, body) VALUES (new.pk, new.title, new.body);
  INSERT INTO pr_trigram (pr_trigram, rowid, title, body) VALUES ('delete', old.pk, old.title, old.body);
  INSERT INTO pr_trigram (rowid, title, body) VALUES (new.pk, new.title, new.body);
END;
INSERT INTO pr_fts (pr_fts) VALUES ('rebuild');
INSERT INTO pr_trigram (pr_trigram) VALUES ('rebuild');
"#,
    // Step 26 (NEX-32): search covers review comments and the headlines
    // of landed commits too, with the same two kinds of index as PRs.
    // `landed_commits` has no integer key: its indexes read it by its
    // implicit rowid, which upserts keep. A VACUUM can renumber such rows,
    // so it must be followed by a `rebuild` of both landed indexes.
    r#"
CREATE VIRTUAL TABLE comment_fts USING fts5 (
  body,
  content = 'review_comments', content_rowid = 'comment_db_id',
  tokenize = "unicode61 remove_diacritics 2",
  prefix = '2 3'
);
CREATE VIRTUAL TABLE comment_trigram USING fts5 (
  body,
  content = 'review_comments', content_rowid = 'comment_db_id',
  tokenize = "trigram remove_diacritics 1"
);
CREATE TRIGGER comment_ai AFTER INSERT ON review_comments BEGIN
  INSERT INTO comment_fts (rowid, body) VALUES (new.comment_db_id, new.body);
  INSERT INTO comment_trigram (rowid, body) VALUES (new.comment_db_id, new.body);
END;
CREATE TRIGGER comment_ad AFTER DELETE ON review_comments BEGIN
  INSERT INTO comment_fts (comment_fts, rowid, body) VALUES ('delete', old.comment_db_id, old.body);
  INSERT INTO comment_trigram (comment_trigram, rowid, body) VALUES ('delete', old.comment_db_id, old.body);
END;
CREATE TRIGGER comment_au AFTER UPDATE OF body ON review_comments
  WHEN old.body IS NOT new.body BEGIN
  INSERT INTO comment_fts (comment_fts, rowid, body) VALUES ('delete', old.comment_db_id, old.body);
  INSERT INTO comment_fts (rowid, body) VALUES (new.comment_db_id, new.body);
  INSERT INTO comment_trigram (comment_trigram, rowid, body) VALUES ('delete', old.comment_db_id, old.body);
  INSERT INTO comment_trigram (rowid, body) VALUES (new.comment_db_id, new.body);
END;
CREATE VIRTUAL TABLE landed_fts USING fts5 (
  headline,
  content = 'landed_commits',
  tokenize = "unicode61 remove_diacritics 2",
  prefix = '2 3'
);
CREATE VIRTUAL TABLE landed_trigram USING fts5 (
  headline,
  content = 'landed_commits',
  tokenize = "trigram remove_diacritics 1"
);
CREATE TRIGGER landed_ai AFTER INSERT ON landed_commits BEGIN
  INSERT INTO landed_fts (rowid, headline) VALUES (new.rowid, new.headline);
  INSERT INTO landed_trigram (rowid, headline) VALUES (new.rowid, new.headline);
END;
CREATE TRIGGER landed_ad AFTER DELETE ON landed_commits BEGIN
  INSERT INTO landed_fts (landed_fts, rowid, headline) VALUES ('delete', old.rowid, old.headline);
  INSERT INTO landed_trigram (landed_trigram, rowid, headline) VALUES ('delete', old.rowid, old.headline);
END;
CREATE TRIGGER landed_au AFTER UPDATE OF headline ON landed_commits
  WHEN old.headline IS NOT new.headline BEGIN
  INSERT INTO landed_fts (landed_fts, rowid, headline) VALUES ('delete', old.rowid, old.headline);
  INSERT INTO landed_fts (rowid, headline) VALUES (new.rowid, new.headline);
  INSERT INTO landed_trigram (landed_trigram, rowid, headline) VALUES ('delete', old.rowid, old.headline);
  INSERT INTO landed_trigram (rowid, headline) VALUES (new.rowid, new.headline);
END;
INSERT INTO comment_fts (comment_fts) VALUES ('rebuild');
INSERT INTO comment_trigram (comment_trigram) VALUES ('rebuild');
INSERT INTO landed_fts (landed_fts) VALUES ('rebuild');
INSERT INTO landed_trigram (landed_trigram) VALUES ('rebuild');
"#,
    // Step 27 (NEX-32): each PR's own commits' messages, for search, with
    // the same two indexes. The detail fetch stores the first 100.
    r#"
CREATE TABLE pr_commits (
  commit_pk INTEGER PRIMARY KEY,
  pr_pk     INTEGER NOT NULL REFERENCES pull_requests (pk) ON DELETE CASCADE,
  oid       TEXT NOT NULL CHECK (length(oid) IN (40, 64)),
  message   TEXT NOT NULL,
  UNIQUE (pr_pk, oid)
) STRICT;
CREATE VIRTUAL TABLE pr_commit_fts USING fts5 (
  message,
  content = 'pr_commits', content_rowid = 'commit_pk',
  tokenize = "unicode61 remove_diacritics 2",
  prefix = '2 3'
);
CREATE VIRTUAL TABLE pr_commit_trigram USING fts5 (
  message,
  content = 'pr_commits', content_rowid = 'commit_pk',
  tokenize = "trigram remove_diacritics 1"
);
CREATE TRIGGER pr_commit_ai AFTER INSERT ON pr_commits BEGIN
  INSERT INTO pr_commit_fts (rowid, message) VALUES (new.commit_pk, new.message);
  INSERT INTO pr_commit_trigram (rowid, message) VALUES (new.commit_pk, new.message);
END;
CREATE TRIGGER pr_commit_ad AFTER DELETE ON pr_commits BEGIN
  INSERT INTO pr_commit_fts (pr_commit_fts, rowid, message) VALUES ('delete', old.commit_pk, old.message);
  INSERT INTO pr_commit_trigram (pr_commit_trigram, rowid, message) VALUES ('delete', old.commit_pk, old.message);
END;
CREATE TRIGGER pr_commit_au AFTER UPDATE OF message ON pr_commits
  WHEN old.message IS NOT new.message BEGIN
  INSERT INTO pr_commit_fts (pr_commit_fts, rowid, message) VALUES ('delete', old.commit_pk, old.message);
  INSERT INTO pr_commit_fts (rowid, message) VALUES (new.commit_pk, new.message);
  INSERT INTO pr_commit_trigram (pr_commit_trigram, rowid, message) VALUES ('delete', old.commit_pk, old.message);
  INSERT INTO pr_commit_trigram (rowid, message) VALUES (new.commit_pk, new.message);
END;
"#,
    // Step 28 (NEX-81): for `pr threads`, each comment's author tie to
    // the repo and its state (a PENDING one is the viewer's unsent
    // review), and whether the viewer may resolve a thread. NULL for
    // rows stored before: not known.
    r#"
ALTER TABLE review_comments ADD COLUMN author_association TEXT;
ALTER TABLE review_comments ADD COLUMN state TEXT;
ALTER TABLE review_threads ADD COLUMN viewer_can_resolve INTEGER
  CHECK (viewer_can_resolve IN (0, 1));
"#,
    // Step 29 (NEX-39): a PR's place in its native stack, written with
    // the details (adding a PR to a stack does not move `updatedAt`).
    // `stack_known` 0: not read yet; 1 with no number: not in a stack.
    // `stack_json`: the stack's layers as the last detail read got them
    // (`stack::Layers`); NULL when not read or not in a stack.
    r#"
ALTER TABLE pull_requests ADD COLUMN stack_known INTEGER NOT NULL DEFAULT 0
  CHECK (stack_known IN (0, 1));
ALTER TABLE pull_requests ADD COLUMN stack_number INTEGER
  CHECK (stack_number IS NULL OR (stack_known = 1 AND stack_number > 0));
ALTER TABLE pull_requests ADD COLUMN stack_size INTEGER
  CHECK ((stack_size IS NULL) = (stack_number IS NULL) AND (stack_size IS NULL OR stack_size > 0));
ALTER TABLE pull_requests ADD COLUMN stack_position INTEGER
  CHECK ((stack_position IS NULL) = (stack_number IS NULL)
         AND (stack_position IS NULL OR stack_position BETWEEN 1 AND stack_size));
ALTER TABLE pull_requests ADD COLUMN stack_base TEXT
  CHECK ((stack_base IS NULL) = (stack_number IS NULL) AND (stack_base IS NULL OR stack_base <> ''));
ALTER TABLE pr_detail_state ADD COLUMN stack_json TEXT
  CHECK (stack_json IS NULL OR (json_valid(stack_json) AND json_type(stack_json) = 'object'));
"#,
    // Step 30 (NEX-119): whether the viewer has read the PR, as GitHub's
    // `isReadByViewer` said at the last list read. It follows the
    // notification thread, so 1 can also mean "no notification". Ordered
    // by its own fetch start (`read_by_viewer_at_ms`): reading a PR does
    // not move its `updatedAt`, and a detail fetch does not ask for it.
    // NULL: not read yet, or GitHub did not say.
    r#"
ALTER TABLE pull_requests ADD COLUMN read_by_viewer INTEGER
  CHECK (read_by_viewer IN (0, 1));
ALTER TABLE pull_requests ADD COLUMN read_by_viewer_at_ms INTEGER
  CHECK (read_by_viewer IS NULL OR read_by_viewer_at_ms IS NOT NULL);
"#,
    // Step 31 (NEX-140): whether a section's last good fetch read every
    // page. With hidden rows (SAML SSO, OAuth-app rules) it is never
    // complete, but a member the token can read and the walk did not see
    // left the search. A complete fetch read every page. NULL: stored
    // before this step, not known.
    r#"
ALTER TABLE sync_state ADD COLUMN last_read_all INTEGER
  CHECK (last_read_all IN (0, 1) AND (last_complete = 0 OR last_read_all = 1));
"#,
    // Step 32 (NEX-151): what reviewers with write access said last
    // (`latestOpinionatedReviews`), with the other details: approvals and
    // change requests. `reviewDecision` is `null` when the base asks for no
    // approval, also after approvals. NULL: not read yet, or the answer
    // could not say. `opinions_json`: those reviews with their text, as
    // the last detail read got them; NULL when not asked.
    r#"
ALTER TABLE pull_requests ADD COLUMN approvals INTEGER
  CHECK (approvals IS NULL OR approvals >= 0);
ALTER TABLE pull_requests ADD COLUMN changes_requested INTEGER
  CHECK ((changes_requested IS NULL) = (approvals IS NULL)
         AND (changes_requested IS NULL OR changes_requested >= 0));
ALTER TABLE pr_detail_state ADD COLUMN opinions_json TEXT
  CHECK (opinions_json IS NULL
         OR (json_valid(opinions_json) AND json_type(opinions_json) = 'object'));
"#,
    // Step 33 (NEX-160): the PR's size (`additions`, `deletions`,
    // `changedFiles`) and GitHub's `mergeable`, with the other details.
    // Each part keeps the head it was read for and the fetch start: a
    // fetch that did not ask keeps them, and a new head makes them unknown
    // on read. NULL: not read yet, or the answer could not say.
    r#"
ALTER TABLE pull_requests ADD COLUMN additions INTEGER
  CHECK (additions IS NULL OR additions >= 0);
ALTER TABLE pull_requests ADD COLUMN deletions INTEGER
  CHECK ((deletions IS NULL) = (additions IS NULL)
         AND (deletions IS NULL OR deletions >= 0));
ALTER TABLE pull_requests ADD COLUMN changed_files INTEGER
  CHECK ((changed_files IS NULL) = (additions IS NULL)
         AND (changed_files IS NULL OR changed_files >= 0));
ALTER TABLE pull_requests ADD COLUMN size_head TEXT;
ALTER TABLE pull_requests ADD COLUMN size_at_ms INTEGER
  CHECK (additions IS NULL OR size_at_ms IS NOT NULL);
ALTER TABLE pull_requests ADD COLUMN mergeable TEXT
  CHECK (mergeable IN ('mergeable', 'conflicting', 'unknown'));
ALTER TABLE pull_requests ADD COLUMN mergeable_head TEXT;
ALTER TABLE pull_requests ADD COLUMN mergeable_at_ms INTEGER
  CHECK (mergeable IS NULL OR mergeable_at_ms IS NOT NULL);
"#,
    // Step 34 (NEX-156): the viewer's Viewed marks on a PR's files, as
    // GitHub gave them for `head_oid`, ordered by their own fetch start.
    // One read replaces the set. A path with no row is unknown, never
    // "unviewed"; `complete` is 0 when the read listed fewer files than
    // GitHub counts, or a mark gic could not read.
    r#"
CREATE TABLE pr_viewed (
  pr_pk         INTEGER PRIMARY KEY REFERENCES pull_requests (pk) ON DELETE CASCADE,
  head_oid      TEXT NOT NULL
                CHECK (length(head_oid) IN (40, 64) AND head_oid NOT GLOB '*[^0-9a-f]*'),
  complete      INTEGER NOT NULL CHECK (complete IN (0, 1)),
  fetched_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE pr_viewed_files (
  pr_pk INTEGER NOT NULL REFERENCES pr_viewed (pr_pk) ON DELETE CASCADE,
  path  TEXT NOT NULL CHECK (path <> ''),
  state TEXT NOT NULL CHECK (state IN ('viewed', 'unviewed', 'dismissed')),
  PRIMARY KEY (pr_pk, path)
) STRICT, WITHOUT ROWID;
"#,
    // Step 35 (NEX-161): comments GitHub hid ("minimized") and why, and
    // the PR's conversation with the other details. `is_minimized` NULL:
    // stored before this step, not known. `conversation_json`: the last
    // comments as the last detail read got them, with the host's count;
    // NULL when not asked, which is not "no comments".
    r#"
ALTER TABLE review_comments ADD COLUMN is_minimized INTEGER
  CHECK (is_minimized IN (0, 1));
ALTER TABLE review_comments ADD COLUMN minimized_reason TEXT
  CHECK (minimized_reason IS NULL OR is_minimized = 1);
ALTER TABLE pr_detail_state ADD COLUMN conversation_json TEXT
  CHECK (conversation_json IS NULL
         OR (json_valid(conversation_json) AND json_type(conversation_json) = 'object'));
"#,
    // Step 36 (NEX-162): where the read of a repo's older events goes on:
    // the cursor of the page after the oldest event of its complete
    // history. NULL: nothing older is to be read, or the history was
    // stored before this step (read from the newest page then).
    r#"
ALTER TABLE event_sync ADD COLUMN older_cursor TEXT
  CHECK (older_cursor IS NULL OR (older_cursor <> '' AND complete_since_ms IS NOT NULL));
"#,
    // Step 37 (NEX-173): each PR's changed files, for the head and base
    // they were read for, ordered by their own fetch start. One read
    // replaces the list. `listed` fewer than `total` (GitHub's count):
    // the list is cut. A list for another head or base is unknown on
    // read. `areas_json`: the change areas of the listed files, kept so
    // the list reads them without the files. `files_error`: why a
    // section's last file-list read failed.
    r#"
CREATE TABLE pr_file_lists (
  pr_pk         INTEGER PRIMARY KEY REFERENCES pull_requests (pk) ON DELETE CASCADE,
  head_oid      TEXT NOT NULL
                CHECK (length(head_oid) IN (40, 64) AND head_oid NOT GLOB '*[^0-9a-f]*'),
  base_ref      TEXT NOT NULL CHECK (base_ref <> ''),
  listed        INTEGER NOT NULL CHECK (listed >= 0),
  total         INTEGER NOT NULL CHECK (total >= listed),
  areas_json    TEXT NOT NULL
                CHECK (json_valid(areas_json) AND json_type(areas_json) = 'array'),
  fetched_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE pr_file_list_files (
  pr_pk       INTEGER NOT NULL REFERENCES pr_file_lists (pr_pk) ON DELETE CASCADE,
  path        TEXT NOT NULL CHECK (path <> ''),
  additions   INTEGER NOT NULL CHECK (additions >= 0),
  deletions   INTEGER NOT NULL CHECK (deletions >= 0),
  change_type TEXT
              CHECK (change_type IN ('added', 'changed', 'copied', 'deleted', 'modified', 'renamed')),
  PRIMARY KEY (pr_pk, path)
) STRICT, WITHOUT ROWID;
CREATE INDEX pr_file_list_files_path ON pr_file_list_files (path);

ALTER TABLE sync_state ADD COLUMN files_error TEXT CHECK (files_error <> '');
"#,
    // Step 38 (NEX-162): a landed commit's PR title and author, read with
    // its link at no extra cost; NULL: stored before this step, or no PR.
    // A run's start and last change (the runs list gives both), and the
    // attempt gic saw fail before a re-run: the only evidence for "passed
    // on retry". NULL: gic saw no failed attempt. Indexes to link a push
    // to its PR by commit.
    r#"
ALTER TABLE landed_commits ADD COLUMN pr_title TEXT
  CHECK (pr_title IS NULL OR pr_state = 'pr');
ALTER TABLE landed_commits ADD COLUMN pr_author TEXT
  CHECK (pr_author IS NULL OR pr_title IS NOT NULL);
ALTER TABLE workflow_runs ADD COLUMN started_at_ms INTEGER;
ALTER TABLE workflow_runs ADD COLUMN updated_at_ms INTEGER;
ALTER TABLE workflow_runs ADD COLUMN failed_attempt INTEGER
  CHECK (failed_attempt IS NULL OR (failed_attempt >= 1 AND failed_attempt < attempt));
CREATE INDEX pr_commits_oid ON pr_commits (oid);
CREATE INDEX pr_head ON pull_requests (repo_db_id, head_sha);
"#,
    // Step 39 (NEX-175): the chain commit a later landed sync reads the
    // history on from, below what it read so far. It must be a row of the
    // repo's stored chain; when that row goes (a force push, a prune), it
    // goes too. NULL: nothing waits below. Events stored as unreached
    // before this step have no frontier: they are mapped again, once.
    r#"
DELETE FROM landed_events WHERE state = 'unreached';
ALTER TABLE landed_sync ADD COLUMN frontier_oid TEXT
  CHECK (frontier_oid IS NULL OR length(frontier_oid) IN (40, 64));
CREATE TRIGGER landed_frontier_on_chain BEFORE INSERT ON landed_sync
  WHEN new.frontier_oid IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM main_chain WHERE repo_db_id = new.repo_db_id AND oid = new.frontier_oid)
BEGIN
  SELECT RAISE(ABORT, 'landed_sync.frontier_oid is not a chain commit');
END;
CREATE TRIGGER landed_frontier_stays_on_chain BEFORE UPDATE OF frontier_oid ON landed_sync
  WHEN new.frontier_oid IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM main_chain WHERE repo_db_id = new.repo_db_id AND oid = new.frontier_oid)
BEGIN
  SELECT RAISE(ABORT, 'landed_sync.frontier_oid is not a chain commit');
END;
CREATE TRIGGER main_chain_frontier_goes AFTER DELETE ON main_chain
BEGIN
  UPDATE landed_sync SET frontier_oid = NULL
  WHERE repo_db_id = old.repo_db_id AND frontier_oid = old.oid;
END;
"#,
    // Step 40 (NEX-170): the PR's head branch name, as GitHub gave it,
    // when the branch is in the PR's own repo; ordered with the other
    // details by fetch start. NULL: not asked, a fork's branch, or stored
    // before this step; a fetch that did not ask keeps it.
    r#"
ALTER TABLE pull_requests ADD COLUMN head_ref TEXT
  CHECK (head_ref IS NULL OR (head_ref <> '' AND detail_fetched_at_ms IS NOT NULL));
"#,
    // Step 41 (NEX-199): whether the viewer may unresolve a thread.
    // GitHub gives one permission for each direction. NULL for rows
    // stored before: not known.
    r#"
ALTER TABLE review_threads ADD COLUMN viewer_can_unresolve INTEGER
  CHECK (viewer_can_unresolve IN (0, 1));
"#,
    // Step 42 (NEX-33): `:xray pr`. Each thread's commit, the first
    // comment's `originalCommit`: `commit_known` 0 on rows stored before
    // this step (not asked), 1 with no oid when GitHub named none. A PR's
    // commit list, oldest first, for the head it was read for, ordered
    // by its own fetch start; `listed` fewer than `total`: GitHub cut it.
    // A commit's files, read when the user unfolds it, kept while a
    // stored commit list of its repo names the commit (the daily prune).
    r#"
ALTER TABLE review_threads ADD COLUMN commit_known INTEGER NOT NULL DEFAULT 0
  CHECK (commit_known IN (0, 1));
ALTER TABLE review_threads ADD COLUMN commit_oid TEXT
  CHECK (commit_oid IS NULL OR (commit_known = 1 AND length(commit_oid) IN (40, 64)
                                AND commit_oid NOT GLOB '*[^0-9a-f]*'));

CREATE TABLE pr_commit_lists (
  pr_pk         INTEGER PRIMARY KEY REFERENCES pull_requests (pk) ON DELETE CASCADE,
  head_oid      TEXT NOT NULL
                CHECK (length(head_oid) IN (40, 64) AND head_oid NOT GLOB '*[^0-9a-f]*'),
  listed        INTEGER NOT NULL CHECK (listed >= 0),
  total         INTEGER NOT NULL CHECK (total >= listed),
  fetched_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE pr_commit_list_commits (
  pr_pk           INTEGER NOT NULL REFERENCES pr_commit_lists (pr_pk) ON DELETE CASCADE,
  position        INTEGER NOT NULL CHECK (position >= 0),
  oid             TEXT NOT NULL
                  CHECK (length(oid) IN (40, 64) AND oid NOT GLOB '*[^0-9a-f]*'),
  headline        TEXT NOT NULL,
  author_name     TEXT,
  author_login    TEXT CHECK (author_login <> ''),
  authored_at_ms  INTEGER,
  committed_at_ms INTEGER NOT NULL,
  additions       INTEGER NOT NULL CHECK (additions >= 0),
  deletions       INTEGER NOT NULL CHECK (deletions >= 0),
  changed_files   INTEGER CHECK (changed_files >= 0),
  PRIMARY KEY (pr_pk, position),
  UNIQUE (pr_pk, oid)
) STRICT, WITHOUT ROWID;
CREATE INDEX pr_commit_list_commits_oid ON pr_commit_list_commits (oid);

CREATE TABLE commit_file_lists (
  repo_db_id    INTEGER NOT NULL REFERENCES repos (repo_db_id) ON DELETE CASCADE,
  oid           TEXT NOT NULL CHECK (length(oid) IN (40, 64) AND oid NOT GLOB '*[^0-9a-f]*'),
  listed        INTEGER NOT NULL CHECK (listed >= 0),
  complete      INTEGER NOT NULL CHECK (complete IN (0, 1)),
  fetched_at_ms INTEGER NOT NULL,
  PRIMARY KEY (repo_db_id, oid)
) STRICT, WITHOUT ROWID;

CREATE TABLE commit_files (
  repo_db_id    INTEGER NOT NULL,
  oid           TEXT NOT NULL,
  position      INTEGER NOT NULL CHECK (position >= 0),
  path          TEXT NOT NULL CHECK (path <> ''),
  previous_path TEXT CHECK (previous_path <> ''),
  status        TEXT NOT NULL CHECK (status <> ''),
  additions     INTEGER NOT NULL CHECK (additions >= 0),
  deletions     INTEGER NOT NULL CHECK (deletions >= 0),
  PRIMARY KEY (repo_db_id, oid, position),
  FOREIGN KEY (repo_db_id, oid) REFERENCES commit_file_lists (repo_db_id, oid) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
"#,
    // Step 43 (NEX-233): PR versions. Each listed commit's CI rollup and
    // parents, read with the list: `facts_known` 0 on rows stored before
    // this step. Per stored list, what its first page told about versions:
    // the base, when the PR was opened, how many timeline events and
    // reviews GitHub listed and counted (fewer listed: cut). The force
    // pushes and base changes of the PR's timeline (oids only for force
    // pushes; NULL: GitHub collected the commit), and its reviews (drafts
    // left out; NULL commit: collected). All go with the list: one
    // transaction, the list's replace rules. `refusals`: newer reads
    // refused for holding fewer force pushes, since `refused_since_ms`
    // (one a day after it is stored).
    r#"
ALTER TABLE pr_commit_list_commits ADD COLUMN facts_known INTEGER NOT NULL DEFAULT 0
  CHECK (facts_known IN (0, 1));
ALTER TABLE pr_commit_list_commits ADD COLUMN ci_state TEXT
  CHECK (ci_state IS NULL OR (facts_known = 1
         AND ci_state IN ('SUCCESS', 'FAILURE', 'PENDING', 'ERROR', 'EXPECTED')));
ALTER TABLE pr_commit_list_commits ADD COLUMN parent_count INTEGER
  CHECK ((parent_count IS NULL) = (facts_known = 0) AND (parent_count IS NULL OR parent_count >= 0));
ALTER TABLE pr_commit_list_commits ADD COLUMN first_parent TEXT
  CHECK (first_parent IS NULL OR (facts_known = 1 AND parent_count >= 1
         AND length(first_parent) IN (40, 64) AND first_parent NOT GLOB '*[^0-9a-f]*'));

CREATE TABLE pr_version_reads (
  pr_pk          INTEGER PRIMARY KEY REFERENCES pr_commit_lists (pr_pk) ON DELETE CASCADE,
  base_oid       TEXT NOT NULL
                 CHECK (length(base_oid) IN (40, 64) AND base_oid NOT GLOB '*[^0-9a-f]*'),
  opened_at_ms   INTEGER NOT NULL,
  events_listed  INTEGER NOT NULL CHECK (events_listed >= 0),
  events_total   INTEGER NOT NULL CHECK (events_total >= events_listed),
  reviews_listed INTEGER NOT NULL CHECK (reviews_listed >= 0),
  reviews_total  INTEGER NOT NULL CHECK (reviews_total >= reviews_listed),
  fetched_at_ms  INTEGER NOT NULL,
  refusals       INTEGER NOT NULL DEFAULT 0 CHECK (refusals >= 0),
  refused_since_ms INTEGER CHECK ((refused_since_ms IS NULL) = (refusals = 0))
) STRICT;

CREATE TABLE pr_timeline_events (
  pr_pk           INTEGER NOT NULL REFERENCES pr_version_reads (pr_pk) ON DELETE CASCADE,
  event_id        TEXT NOT NULL CHECK (event_id <> ''),
  position        INTEGER NOT NULL CHECK (position >= 0),
  kind            TEXT NOT NULL CHECK (kind IN ('head_force_push', 'base_change', 'base_force_push')),
  occurred_at_ms  INTEGER NOT NULL,
  actor_login     TEXT CHECK (actor_login <> ''),
  before_oid      TEXT CHECK (before_oid IS NULL OR (kind <> 'base_change'
                  AND length(before_oid) IN (40, 64) AND before_oid NOT GLOB '*[^0-9a-f]*')),
  before_headline TEXT CHECK (before_headline IS NULL OR (kind = 'head_force_push' AND before_oid IS NOT NULL)),
  before_ci       TEXT CHECK (before_ci IS NULL OR (kind = 'head_force_push' AND before_oid IS NOT NULL
                  AND before_ci IN ('SUCCESS', 'FAILURE', 'PENDING', 'ERROR', 'EXPECTED'))),
  after_oid       TEXT CHECK (after_oid IS NULL OR (kind <> 'base_change'
                  AND length(after_oid) IN (40, 64) AND after_oid NOT GLOB '*[^0-9a-f]*')),
  after_ci        TEXT CHECK (after_ci IS NULL OR (kind = 'head_force_push' AND after_oid IS NOT NULL
                  AND after_ci IN ('SUCCESS', 'FAILURE', 'PENDING', 'ERROR', 'EXPECTED'))),
  PRIMARY KEY (pr_pk, event_id),
  UNIQUE (pr_pk, position)
) STRICT, WITHOUT ROWID;

CREATE TABLE pr_version_reviews (
  pr_pk           INTEGER NOT NULL REFERENCES pr_version_reads (pr_pk) ON DELETE CASCADE,
  review_id       TEXT NOT NULL CHECK (review_id <> ''),
  position        INTEGER NOT NULL CHECK (position >= 0),
  author_login    TEXT CHECK (author_login <> ''),
  state           TEXT NOT NULL
                  CHECK (state IN ('APPROVED', 'CHANGES_REQUESTED', 'COMMENTED', 'DISMISSED')),
  submitted_at_ms INTEGER,
  commit_oid      TEXT CHECK (commit_oid IS NULL
                  OR (length(commit_oid) IN (40, 64) AND commit_oid NOT GLOB '*[^0-9a-f]*')),
  PRIMARY KEY (pr_pk, review_id),
  UNIQUE (pr_pk, position)
) STRICT, WITHOUT ROWID;
"#,
    // Step 44 (NEX-233): two versions of a PR compared, by their heads
    // (`a` the older). Two commits never change, so a compare is kept
    // with its PR; it is written whole, after every step of its read.
    // `base_oid`: the PR's base at the read; `a_base`, `b_base`: each
    // head's merge base with it (NULL: not known, a head in the base).
    // `how`: pushed and rewritten share one merge base, new_base has two,
    // base_not_known lacks one. `complete` 0: GitHub or the tree walk
    // stopped at 300 paths. Per path: the objects at both heads (NULL:
    // absent or not given), line counts (only for one merge base; NULL:
    // not counted), why it cannot be counted, and whether only the new
    // base changed it (only for new_base; NULL: not known). Counts only
    // fill a file not counted yet; a compare read again keeps the counts
    // of the same path and objects.
    r#"
CREATE TABLE version_compares (
  pr_pk         INTEGER NOT NULL REFERENCES pull_requests (pk) ON DELETE CASCADE,
  a_oid         TEXT NOT NULL CHECK (length(a_oid) IN (40, 64) AND a_oid NOT GLOB '*[^0-9a-f]*'),
  b_oid         TEXT NOT NULL CHECK (length(b_oid) IN (40, 64) AND b_oid NOT GLOB '*[^0-9a-f]*'),
  base_oid      TEXT NOT NULL CHECK (length(base_oid) IN (40, 64) AND base_oid NOT GLOB '*[^0-9a-f]*'),
  a_base        TEXT CHECK (a_base IS NULL OR (length(a_base) IN (40, 64) AND a_base NOT GLOB '*[^0-9a-f]*')),
  b_base        TEXT CHECK (b_base IS NULL OR (length(b_base) IN (40, 64) AND b_base NOT GLOB '*[^0-9a-f]*')),
  how           TEXT NOT NULL CHECK (how IN ('pushed', 'rewritten', 'new_base', 'base_not_known')),
  complete      INTEGER NOT NULL CHECK (complete IN (0, 1)),
  fetched_at_ms INTEGER NOT NULL,
  CHECK (a_oid <> b_oid),
  CHECK (how NOT IN ('pushed', 'rewritten') OR (a_base IS NOT NULL AND a_base = b_base)),
  CHECK (how <> 'new_base' OR (a_base IS NOT NULL AND b_base IS NOT NULL AND a_base <> b_base)),
  CHECK (how <> 'base_not_known' OR a_base IS NULL OR b_base IS NULL),
  PRIMARY KEY (pr_pk, a_oid, b_oid)
) STRICT, WITHOUT ROWID;

CREATE TABLE version_compare_files (
  pr_pk         INTEGER NOT NULL,
  a_oid         TEXT NOT NULL,
  b_oid         TEXT NOT NULL,
  position      INTEGER NOT NULL CHECK (position >= 0),
  path          TEXT NOT NULL CHECK (path <> ''),
  previous_path TEXT CHECK (previous_path <> ''),
  status        TEXT NOT NULL CHECK (status <> ''),
  is_dir        INTEGER NOT NULL CHECK (is_dir IN (0, 1)),
  a_blob        TEXT CHECK (a_blob IS NULL OR (length(a_blob) IN (40, 64) AND a_blob NOT GLOB '*[^0-9a-f]*')),
  b_blob        TEXT CHECK (b_blob IS NULL OR (length(b_blob) IN (40, 64) AND b_blob NOT GLOB '*[^0-9a-f]*')),
  additions     INTEGER CHECK (additions >= 0),
  deletions     INTEGER CHECK (deletions >= 0),
  no_count      TEXT CHECK (no_count IN ('binary', 'too_large', 'not_text', 'not_given')),
  from_base     INTEGER CHECK (from_base IN (0, 1)),
  CHECK ((additions IS NULL) = (deletions IS NULL)),
  CHECK (no_count IS NULL OR additions IS NULL),
  CHECK (is_dir = 0 OR (additions IS NULL AND no_count IS NULL)),
  PRIMARY KEY (pr_pk, a_oid, b_oid, position),
  FOREIGN KEY (pr_pk, a_oid, b_oid)
    REFERENCES version_compares (pr_pk, a_oid, b_oid) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

-- Counts only for one merge base, the base's own files only for two.
CREATE TRIGGER version_compare_files_fit_insert
BEFORE INSERT ON version_compare_files
WHEN ((NEW.additions IS NOT NULL OR NEW.no_count IS NOT NULL)
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid)
          NOT IN ('pushed', 'rewritten'))
  OR (NEW.from_base IS NOT NULL
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid)
          <> 'new_base')
BEGIN
  SELECT RAISE(ABORT, 'a compared file does not fit its compare');
END;

CREATE TRIGGER version_compare_files_fit_update
BEFORE UPDATE OF additions, deletions, no_count, from_base ON version_compare_files
WHEN ((NEW.additions IS NOT NULL OR NEW.no_count IS NOT NULL)
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid)
          NOT IN ('pushed', 'rewritten'))
  OR (NEW.from_base IS NOT NULL
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid)
          <> 'new_base')
BEGIN
  SELECT RAISE(ABORT, 'a compared file does not fit its compare');
END;
"#,
    // Step 45 (NEX-237): who wrote a PR, a review or a comment, as GitHub
    // types the account: `author_kind` 'user' or 'bot'; NULL: not known
    // (no account given, or a type new to gic). It replaces
    // `author_is_bot`. Every query that stored a row asked `__typename`,
    // and only `Bot` set the flag; the other types that write PRs,
    // reviews and comments (`User`, `Mannequin`) are users. So a stored
    // row with an account becomes 'user' or 'bot'; stored reviews and
    // comments get `kind` in place of `bot` the same way. `bot_approvals`
    // and `bot_changes_requested`: those of `approvals` and
    // `changes_requested` by bots; NULL: not known (stored before this
    // step, until the next read).
    r#"
ALTER TABLE pull_requests ADD COLUMN author_kind TEXT
  CHECK (author_kind IS NULL OR (author_kind IN ('user', 'bot') AND author_login IS NOT NULL));
UPDATE pull_requests SET author_kind = CASE WHEN author_is_bot THEN 'bot' ELSE 'user' END
  WHERE author_login IS NOT NULL;
ALTER TABLE pull_requests DROP COLUMN author_is_bot;
ALTER TABLE review_comments ADD COLUMN author_kind TEXT
  CHECK (author_kind IS NULL OR (author_kind IN ('user', 'bot') AND author_login IS NOT NULL));
UPDATE review_comments SET author_kind = CASE WHEN author_is_bot THEN 'bot' ELSE 'user' END
  WHERE author_login IS NOT NULL;
ALTER TABLE review_comments DROP COLUMN author_is_bot;
UPDATE pr_detail_state SET
  reviews_json = (
    SELECT json_group_array(json(json_set(json_remove(j.value, '$.bot'), '$.kind',
             CASE WHEN j.value ->> 'author' IS NULL THEN NULL
                  WHEN j.value ->> 'bot' THEN 'bot' ELSE 'user' END)) ORDER BY j.key)
    FROM json_each(reviews_json) j),
  opinions_json = CASE WHEN opinions_json IS NOT NULL THEN json_set(opinions_json, '$.reviews', json((
    SELECT json_group_array(json(json_set(json_remove(j.value, '$.bot'), '$.kind',
             CASE WHEN j.value ->> 'author' IS NULL THEN NULL
                  WHEN j.value ->> 'bot' THEN 'bot' ELSE 'user' END)) ORDER BY j.key)
    FROM json_each(opinions_json, '$.reviews') j))) END,
  conversation_json = CASE WHEN conversation_json IS NOT NULL THEN json_set(conversation_json, '$.comments', json((
    SELECT json_group_array(json(json_set(json_remove(j.value, '$.bot'), '$.kind',
             CASE WHEN j.value ->> 'author' IS NULL THEN NULL
                  WHEN j.value ->> 'bot' THEN 'bot' ELSE 'user' END)) ORDER BY j.key)
    FROM json_each(conversation_json, '$.comments') j))) END;
ALTER TABLE pull_requests ADD COLUMN bot_approvals INTEGER
  CHECK (bot_approvals IS NULL OR (approvals IS NOT NULL AND bot_approvals BETWEEN 0 AND approvals));
ALTER TABLE pull_requests ADD COLUMN bot_changes_requested INTEGER
  CHECK ((bot_changes_requested IS NULL) = (bot_approvals IS NULL)
         AND (bot_changes_requested IS NULL
              OR bot_changes_requested BETWEEN 0 AND changes_requested));
"#,
    // Step 46 (NEX-244): a commit's file has no line counts when GitHub
    // gave none: `additions` and `deletions` NULL. A binary, and a diff
    // too large to show, come with no patch and 0/0; a rename or a copy
    // with no change has 0/0 and a count. Stored rows kept no word of the
    // patch, so a 0/0 row that is neither becomes NULL, as the same
    // answer read now would. A compared file that is not UTF-8 text (GitHub
    // sends its text changed) cannot be counted: `no_count` 'not_utf8'.
    // Both tables are built again to change their column checks; the compare
    // triggers go with the old table and are made again.
    r#"
CREATE TABLE commit_files_new (
  repo_db_id    INTEGER NOT NULL,
  oid           TEXT NOT NULL,
  position      INTEGER NOT NULL CHECK (position >= 0),
  path          TEXT NOT NULL CHECK (path <> ''),
  previous_path TEXT CHECK (previous_path <> ''),
  status        TEXT NOT NULL CHECK (status <> ''),
  additions     INTEGER CHECK (additions >= 0),
  deletions     INTEGER CHECK (deletions >= 0),
  CHECK ((additions IS NULL) = (deletions IS NULL)),
  CHECK (additions IS NOT NULL OR status NOT IN ('renamed', 'copied')),
  PRIMARY KEY (repo_db_id, oid, position),
  FOREIGN KEY (repo_db_id, oid) REFERENCES commit_file_lists (repo_db_id, oid) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
INSERT INTO commit_files_new
  SELECT repo_db_id, oid, position, path, previous_path, status,
         CASE WHEN additions = 0 AND deletions = 0 AND status NOT IN ('renamed', 'copied') THEN NULL
              ELSE additions END,
         CASE WHEN additions = 0 AND deletions = 0 AND status NOT IN ('renamed', 'copied') THEN NULL
              ELSE deletions END
  FROM commit_files;
DROP TABLE commit_files;
ALTER TABLE commit_files_new RENAME TO commit_files;

CREATE TABLE version_compare_files_new (
  pr_pk         INTEGER NOT NULL,
  a_oid         TEXT NOT NULL,
  b_oid         TEXT NOT NULL,
  position      INTEGER NOT NULL CHECK (position >= 0),
  path          TEXT NOT NULL CHECK (path <> ''),
  previous_path TEXT CHECK (previous_path <> ''),
  status        TEXT NOT NULL CHECK (status <> ''),
  is_dir        INTEGER NOT NULL CHECK (is_dir IN (0, 1)),
  a_blob        TEXT CHECK (a_blob IS NULL OR (length(a_blob) IN (40, 64) AND a_blob NOT GLOB '*[^0-9a-f]*')),
  b_blob        TEXT CHECK (b_blob IS NULL OR (length(b_blob) IN (40, 64) AND b_blob NOT GLOB '*[^0-9a-f]*')),
  additions     INTEGER CHECK (additions >= 0),
  deletions     INTEGER CHECK (deletions >= 0),
  no_count      TEXT CHECK (no_count IN ('binary', 'too_large', 'not_text', 'not_given', 'not_utf8')),
  from_base     INTEGER CHECK (from_base IN (0, 1)),
  CHECK ((additions IS NULL) = (deletions IS NULL)),
  CHECK (no_count IS NULL OR additions IS NULL),
  CHECK (is_dir = 0 OR (additions IS NULL AND no_count IS NULL)),
  PRIMARY KEY (pr_pk, a_oid, b_oid, position),
  FOREIGN KEY (pr_pk, a_oid, b_oid)
    REFERENCES version_compares (pr_pk, a_oid, b_oid) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
INSERT INTO version_compare_files_new SELECT * FROM version_compare_files;
DROP TABLE version_compare_files;
ALTER TABLE version_compare_files_new RENAME TO version_compare_files;

-- Counts only for one merge base, the base's own files only for two.
CREATE TRIGGER version_compare_files_fit_insert
BEFORE INSERT ON version_compare_files
WHEN ((NEW.additions IS NOT NULL OR NEW.no_count IS NOT NULL)
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid)
          NOT IN ('pushed', 'rewritten'))
  OR (NEW.from_base IS NOT NULL
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid)
          <> 'new_base')
BEGIN
  SELECT RAISE(ABORT, 'a compared file does not fit its compare');
END;

CREATE TRIGGER version_compare_files_fit_update
BEFORE UPDATE OF additions, deletions, no_count, from_base ON version_compare_files
WHEN ((NEW.additions IS NOT NULL OR NEW.no_count IS NOT NULL)
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid)
          NOT IN ('pushed', 'rewritten'))
  OR (NEW.from_base IS NOT NULL
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid)
          <> 'new_base')
BEGIN
  SELECT RAISE(ABORT, 'a compared file does not fit its compare');
END;
"#,
    // Step 47 (NEX-247): after a new base, the size of the PR's own change
    // to a file at each version, each head against its merge base, as
    // GitHub's compare of the two counts it: `own_additions`,
    // `own_deletions` at the newer version, `was_additions`,
    // `was_deletions` at the older one; all four or none. Only for a file
    // the PR changed (`from_base` 0) of a new_base compare, never with the
    // counts between the heads (`additions`), and never for a directory.
    // Such a file GitHub gives no count for says why in `no_count`
    // ('not_given'). The triggers are made again to say so.
    // `own_complete`: GitHub listed each version's whole own change (0: a
    // list stopped at 300 files); only for new_base, NULL when not read.
    // Review of #294: a rename or a copy GitHub sends with no patch and
    // 0/0 has no count (a renamed binary that changed reads so too:
    // yarnpkg/berry 3ad9e35); `commit_files` is built again without the
    // check that a rename always has a count, and stored 0/0 renames and
    // copies (commit files, and compared files of a push) become no count.
    r#"
ALTER TABLE version_compares ADD COLUMN own_complete INTEGER
  CHECK (own_complete IS NULL OR (own_complete IN (0, 1) AND how = 'new_base'));

CREATE TABLE commit_files_new (
  repo_db_id    INTEGER NOT NULL,
  oid           TEXT NOT NULL,
  position      INTEGER NOT NULL CHECK (position >= 0),
  path          TEXT NOT NULL CHECK (path <> ''),
  previous_path TEXT CHECK (previous_path <> ''),
  status        TEXT NOT NULL CHECK (status <> ''),
  additions     INTEGER CHECK (additions >= 0),
  deletions     INTEGER CHECK (deletions >= 0),
  CHECK ((additions IS NULL) = (deletions IS NULL)),
  PRIMARY KEY (repo_db_id, oid, position),
  FOREIGN KEY (repo_db_id, oid) REFERENCES commit_file_lists (repo_db_id, oid) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
INSERT INTO commit_files_new
  SELECT repo_db_id, oid, position, path, previous_path, status,
         CASE WHEN additions = 0 AND deletions = 0 AND status IN ('renamed', 'copied') THEN NULL
              ELSE additions END,
         CASE WHEN additions = 0 AND deletions = 0 AND status IN ('renamed', 'copied') THEN NULL
              ELSE deletions END
  FROM commit_files;
DROP TABLE commit_files;
ALTER TABLE commit_files_new RENAME TO commit_files;

UPDATE version_compare_files SET additions = NULL, deletions = NULL, no_count = 'not_given'
  WHERE additions = 0 AND deletions = 0 AND status IN ('renamed', 'copied');

ALTER TABLE version_compare_files ADD COLUMN own_additions INTEGER
  CHECK (own_additions IS NULL
         OR (own_additions >= 0 AND additions IS NULL AND no_count IS NULL AND is_dir = 0));
ALTER TABLE version_compare_files ADD COLUMN own_deletions INTEGER
  CHECK ((own_deletions IS NULL) = (own_additions IS NULL)
         AND (own_deletions IS NULL OR own_deletions >= 0));
ALTER TABLE version_compare_files ADD COLUMN was_additions INTEGER
  CHECK ((was_additions IS NULL) = (own_additions IS NULL)
         AND (was_additions IS NULL OR was_additions >= 0));
ALTER TABLE version_compare_files ADD COLUMN was_deletions INTEGER
  CHECK ((was_deletions IS NULL) = (own_additions IS NULL)
         AND (was_deletions IS NULL OR was_deletions >= 0));

DROP TRIGGER version_compare_files_fit_insert;
DROP TRIGGER version_compare_files_fit_update;

-- Counts between the heads only for one merge base; the PR's own change
-- only for a file the PR changed after a new base; why a file has no
-- count for either of them; the base's own files only for a new base.
CREATE TRIGGER version_compare_files_fit_insert
BEFORE INSERT ON version_compare_files
WHEN (NEW.additions IS NOT NULL
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid)
          NOT IN ('pushed', 'rewritten'))
  OR ((NEW.own_additions IS NOT NULL OR NEW.no_count IS NOT NULL)
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid)
          NOT IN ('pushed', 'rewritten', 'new_base'))
  OR ((NEW.own_additions IS NOT NULL OR NEW.no_count IS NOT NULL)
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid) = 'new_base'
      AND NEW.from_base IS NOT 0)
  OR (NEW.own_additions IS NOT NULL
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid) <> 'new_base')
  OR (NEW.from_base IS NOT NULL
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid)
          <> 'new_base')
BEGIN
  SELECT RAISE(ABORT, 'a compared file does not fit its compare');
END;

CREATE TRIGGER version_compare_files_fit_update
BEFORE UPDATE OF additions, deletions, no_count, from_base, own_additions, own_deletions,
                 was_additions, was_deletions ON version_compare_files
WHEN (NEW.additions IS NOT NULL
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid)
          NOT IN ('pushed', 'rewritten'))
  OR ((NEW.own_additions IS NOT NULL OR NEW.no_count IS NOT NULL)
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid)
          NOT IN ('pushed', 'rewritten', 'new_base'))
  OR ((NEW.own_additions IS NOT NULL OR NEW.no_count IS NOT NULL)
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid) = 'new_base'
      AND NEW.from_base IS NOT 0)
  OR (NEW.own_additions IS NOT NULL
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid) <> 'new_base')
  OR (NEW.from_base IS NOT NULL
      AND (SELECT how FROM version_compares
           WHERE pr_pk = NEW.pr_pk AND a_oid = NEW.a_oid AND b_oid = NEW.b_oid)
          <> 'new_base')
BEGIN
  SELECT RAISE(ABORT, 'a compared file does not fit its compare');
END;
"#,
    // Step 48 (NEX-234): `:xray path`. PRs merged into a repo's default
    // branch, from GitHub's search, with their first 100 files and each
    // reviewer's last review: a merged PR's files never change. A window
    // per repo says which merge times are stored whole, for one branch;
    // a new default branch drops both. Authors and reviewers keep their
    // kind as GitHub types the account (NEX-237; NULL, `null`: not
    // known). `path_facts`: the repo's default
    // branch and the CODEOWNERS file that applies, as one read found it
    // (`none`: no file in the three places; `too_large`, `binary`: a file
    // gic cannot read), with the lines GitHub reports errors on (NULL:
    // no list). `path_kinds`: what a path is on the default branch.
    r#"
CREATE TABLE merged_windows (
  repo_db_id    INTEGER PRIMARY KEY REFERENCES repos ON DELETE CASCADE,
  branch        TEXT NOT NULL CHECK (branch <> ''),
  from_ms       INTEGER NOT NULL,
  to_ms         INTEGER NOT NULL CHECK (to_ms >= from_ms),
  fetched_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE merged_prs (
  repo_db_id    INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  number        INTEGER NOT NULL CHECK (number > 0),
  branch        TEXT NOT NULL CHECK (branch <> ''),
  title         TEXT NOT NULL,
  author_login  TEXT CHECK (author_login <> ''),
  author_kind   TEXT
                CHECK (author_kind IS NULL OR (author_kind IN ('user', 'bot') AND author_login IS NOT NULL)),
  merged_at_ms  INTEGER NOT NULL,
  merge_oid     TEXT CHECK (merge_oid IS NULL
                  OR (length(merge_oid) IN (40, 64) AND merge_oid NOT GLOB '*[^0-9a-f]*')),
  listed        INTEGER NOT NULL CHECK (listed BETWEEN 0 AND 100),
  total         INTEGER NOT NULL CHECK (total >= listed),
  reviews_json  TEXT NOT NULL
                CHECK (json_valid(reviews_json) AND json_type(reviews_json) = 'array'),
  reviews_total INTEGER NOT NULL CHECK (reviews_total >= json_array_length(reviews_json)),
  fetched_at_ms INTEGER NOT NULL,
  PRIMARY KEY (repo_db_id, number)
) STRICT;
CREATE INDEX merged_prs_time ON merged_prs (repo_db_id, merged_at_ms);

CREATE TABLE merged_pr_files (
  repo_db_id INTEGER NOT NULL,
  number     INTEGER NOT NULL,
  path       TEXT NOT NULL CHECK (path <> ''),
  PRIMARY KEY (repo_db_id, number, path),
  FOREIGN KEY (repo_db_id, number) REFERENCES merged_prs (repo_db_id, number) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX merged_pr_files_path ON merged_pr_files (repo_db_id, path);

CREATE TABLE path_facts (
  repo_db_id    INTEGER PRIMARY KEY REFERENCES repos ON DELETE CASCADE,
  branch        TEXT CHECK (branch <> ''),
  owners        TEXT NOT NULL CHECK (owners IN ('none', 'text', 'too_large', 'binary')),
  owners_place  TEXT CHECK ((owners = 'none') = (owners_place IS NULL)),
  owners_text   TEXT CHECK ((owners = 'text') = (owners_text IS NOT NULL)),
  owner_errors  TEXT CHECK (owner_errors IS NULL OR (owners = 'text' AND json_valid(owner_errors)
                                                     AND json_type(owner_errors) = 'array')),
  fetched_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE path_kinds (
  repo_db_id    INTEGER NOT NULL REFERENCES path_facts ON DELETE CASCADE,
  path          TEXT NOT NULL CHECK (path <> ''),
  kind          TEXT NOT NULL CHECK (kind IN ('file', 'folder', 'missing', 'other')),
  fetched_at_ms INTEGER NOT NULL,
  PRIMARY KEY (repo_db_id, path)
) STRICT, WITHOUT ROWID;
"#,
    // Step 49 (NEX-262): a landed commit's PR author keeps its kind as
    // GitHub types the account (NEX-237), for landed's Bots tab. NULL:
    // not known, also for every row stored before.
    r#"
ALTER TABLE landed_commits ADD COLUMN pr_author_kind TEXT
  CHECK (pr_author_kind IS NULL OR (pr_author_kind IN ('user', 'bot') AND pr_author IS NOT NULL));
"#,
    // Step 50 (NEX-263, founder 2026-11-01): each finished check run a PR
    // detail read, kept 30 days per repo, so a check shows against its
    // median. Keyed on the run's stable `run:<database ID>`; a run read
    // again replaces its row.
    r#"
CREATE TABLE check_history (
  repo_db_id      INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  check_key       TEXT NOT NULL CHECK (check_key LIKE 'run:_%'),
  name            TEXT NOT NULL,
  workflow        TEXT,
  head_oid        TEXT NOT NULL CHECK (head_oid <> ''),
  conclusion      TEXT NOT NULL CHECK (conclusion <> ''),
  started_at_ms   INTEGER NOT NULL,
  completed_at_ms INTEGER NOT NULL CHECK (completed_at_ms >= started_at_ms),
  PRIMARY KEY (repo_db_id, check_key)
) STRICT, WITHOUT ROWID;
-- The prune finds old rows of every repo by their end; a read walks one
-- repo's rows by the primary key.
CREATE INDEX check_history_end ON check_history (completed_at_ms);
"#,
    // Step 51 (NEX-261, founder 2026-11-01): when my review was asked,
    // read after a sync of the review-requested search. `asked_updated_ms`:
    // the PR's `updated_at_ms` the read was for (a new request moves it);
    // `asked_read_ms`: when it was read. `asked_at_ms` NULL: not known (a
    // request through one of several teams, or older than the events
    // read). `sync_state.asks_error`: why the last read failed.
    r#"
ALTER TABLE pull_requests ADD COLUMN asked_updated_ms INTEGER;
ALTER TABLE pull_requests ADD COLUMN asked_read_ms INTEGER
  CHECK ((asked_read_ms IS NULL) = (asked_updated_ms IS NULL));
ALTER TABLE pull_requests ADD COLUMN asked_at_ms INTEGER
  CHECK (asked_at_ms IS NULL OR asked_read_ms IS NOT NULL);
-- Why the last read of the section's request times failed; NULL: it
-- did not.
ALTER TABLE sync_state ADD COLUMN asks_error TEXT;
"#,
    // Step 52 (NEX-263, founder 2026-11-01): the PR's life line. When it
    // merged and closed, and its first reviews (`reviews`: as
    // `reviews_json` holds them; `total`: the host's count), from the
    // detail read. NULL: a snapshot from before this step, not known.
    r#"
ALTER TABLE pr_detail_state ADD COLUMN life_json TEXT
  CHECK (life_json IS NULL
         OR (json_valid(life_json) AND json_type(life_json) = 'object'
             AND json_type(life_json, '$.reviews') = 'array'
             AND json_type(life_json, '$.total') = 'integer'
             AND json_extract(life_json, '$.total') >= json_array_length(life_json, '$.reviews')));
"#,
    // Step 53 (NEX-261, founder 2026-11-02): what changed since my latest
    // review of a PR, read after a sync of the review-requested or the
    // reviewed-by-me search. One row per PR, for the head, my review and
    // the PR's update it was read for; a row shows only while they are
    // the PR's own. `commits` NULL: the reviewed commit is not among the
    // last 100 (a force push rewrote it). `dismissed_*`: from the
    // dismissal event of a dismissed review, NULL when not read.
    // `sync_state.since_error`: why the section's last read failed.
    r#"
CREATE TABLE review_since (
  pr_pk             INTEGER PRIMARY KEY REFERENCES pull_requests ON DELETE CASCADE,
  updated_ms        INTEGER NOT NULL,
  read_ms           INTEGER NOT NULL,
  head_oid          TEXT NOT NULL CHECK (head_oid <> ''),
  review_oid        TEXT NOT NULL CHECK (review_oid <> ''),
  review_at_ms      INTEGER NOT NULL,
  review_state      TEXT NOT NULL CHECK (review_state <> ''),
  commits           INTEGER CHECK (commits IS NULL OR commits >= 0),
  forced            INTEGER NOT NULL CHECK (forced >= 0),
  forced_more       INTEGER NOT NULL CHECK (forced_more IN (0, 1) AND (forced_more = 0 OR forced > 0)),
  dismissed_from    TEXT CHECK (dismissed_from IS NULL OR dismissed_from <> ''),
  dismissed_by_push INTEGER CHECK (dismissed_by_push IS NULL OR dismissed_by_push IN (0, 1)),
  -- A dismissal's facts belong to a dismissed review only.
  CHECK (review_state = 'DISMISSED' OR (dismissed_from IS NULL AND dismissed_by_push IS NULL)),
  -- No commit is after the reviewed one when it is the head.
  CHECK (head_oid <> review_oid OR (commits IS 0 AND forced = 0))
) STRICT;
-- Why the last read of the section's changes since my review failed;
-- NULL: it did not.
ALTER TABLE sync_state ADD COLUMN since_error TEXT;
"#,
    // Step 54 (NEX-261, founder 2026-11-02): the issues a `:next` row
    // closes and the open PRs that close each, for its duplicates. One
    // row per PR, for the PR's update it was read for; a row shows only
    // while that is the PR's own. `links_json`: `links::to_stored`.
    // `sync_state.links_error`: why the section's last read failed.
    r#"
CREATE TABLE issue_links (
  pr_pk      INTEGER PRIMARY KEY REFERENCES pull_requests ON DELETE CASCADE,
  updated_ms INTEGER NOT NULL,
  read_ms    INTEGER NOT NULL,
  -- `IS` and `coalesce`: a missing key gives NULL, which a CHECK lets
  -- pass.
  links_json TEXT NOT NULL CHECK (
    json_valid(links_json)
    AND json_type(links_json, '$.issues') IS 'array'
    AND coalesce(json_type(links_json, '$.more') IN ('true', 'false'), 0))
) STRICT;
-- Why the last read of the section's issue links failed; NULL: it did
-- not.
ALTER TABLE sync_state ADD COLUMN links_error TEXT;
"#,
    // Step 55 (NEX-258, founder 2026-11-02: commit steps): each file's
    // patch is kept with its commit's file list. A commit never changes
    // once made, so a kept patch is never stale. `patches` says the list
    // was read with them; a list stored before keeps 0 and is read again
    // when a commit step needs it. A list without patches holds none.
    r#"
ALTER TABLE commit_file_lists ADD COLUMN patches INTEGER NOT NULL DEFAULT 0
  CHECK (patches IN (0, 1));
ALTER TABLE commit_files ADD COLUMN patch TEXT;
CREATE TRIGGER commit_files_patch_insert BEFORE INSERT ON commit_files
  WHEN NEW.patch IS NOT NULL AND (SELECT patches FROM commit_file_lists
    WHERE repo_db_id = NEW.repo_db_id AND oid = NEW.oid) IS NOT 1
  BEGIN SELECT RAISE(ABORT, 'a patch in a list read without patches'); END;
"#,
    // Step 56 (founder report 2026-11-05): a landed commit's merged PR
    // size, as the landed sync reads it. A merged PR's size does not
    // change. `pr_size_at_ms` says it was read: NULL counts with it mean
    // the host gave none. NULL: not read, also for every row stored
    // before.
    r#"
ALTER TABLE landed_commits ADD COLUMN pr_size_at_ms INTEGER
  CHECK (pr_size_at_ms IS NULL OR pr_state = 'pr');
ALTER TABLE landed_commits ADD COLUMN pr_additions INTEGER
  CHECK (pr_additions IS NULL OR (pr_additions >= 0 AND pr_size_at_ms IS NOT NULL));
ALTER TABLE landed_commits ADD COLUMN pr_deletions INTEGER
  CHECK ((pr_deletions IS NULL) = (pr_additions IS NULL)
         AND (pr_deletions IS NULL OR pr_deletions >= 0));
ALTER TABLE landed_commits ADD COLUMN pr_changed_files INTEGER
  CHECK ((pr_changed_files IS NULL) = (pr_additions IS NULL)
         AND (pr_changed_files IS NULL OR pr_changed_files >= 0));
"#,
    // Step 57 (founder report 2026-11-06): the PR of a push to a branch,
    // as the events sync read it by the pushed commit, with the PR's head
    // and size at that read. One row per event: an open PR's size
    // changes with each push, and each new push is read again. NULL PR:
    // the host gave none from the branch, or more than one. `due`: a later
    // read on the push's branch found a PR, so this no-PR read is asked
    // again. `failures`: strikes, reads that failed alone since the last
    // good one; a backoff holds the push (review of #430).
    // `held_until_ms`: a read that failed for others' fault holds the
    // push until then, with no strike (second review of #430).
    r#"
CREATE TABLE event_pr_reads (
  event_key     TEXT PRIMARY KEY REFERENCES events ON DELETE CASCADE,
  repo_db_id    INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  read_at_ms    INTEGER,
  pr_number     INTEGER CHECK (pr_number IS NULL OR pr_number > 0),
  head_oid      TEXT CHECK (head_oid IS NULL OR (length(head_oid) IN (40, 64)
                                                 AND head_oid NOT GLOB '*[^0-9a-f]*')),
  additions     INTEGER CHECK (additions IS NULL OR additions >= 0),
  deletions     INTEGER CHECK (deletions IS NULL OR deletions >= 0),
  changed_files INTEGER CHECK (changed_files IS NULL OR changed_files >= 0),
  due           INTEGER NOT NULL DEFAULT 0 CHECK (due IN (0, 1)),
  failures      INTEGER NOT NULL DEFAULT 0 CHECK (failures >= 0),
  failed_at_ms  INTEGER,
  held_until_ms INTEGER,
  CHECK ((pr_number IS NULL) = (head_oid IS NULL)
         AND (pr_number IS NULL OR read_at_ms IS NOT NULL)),
  CHECK ((additions IS NULL) = (deletions IS NULL)
         AND (additions IS NULL) = (changed_files IS NULL)
         AND (additions IS NULL OR pr_number IS NOT NULL)),
  CHECK ((failures = 0) = (failed_at_ms IS NULL)
         AND (read_at_ms IS NOT NULL OR failures > 0 OR held_until_ms IS NOT NULL)),
  CHECK (held_until_ms IS NULL OR pr_number IS NULL),
  CHECK (due = 0 OR (pr_number IS NULL AND read_at_ms IS NOT NULL AND failures = 0))
) STRICT;
CREATE INDEX event_pr_reads_by_pr ON event_pr_reads (repo_db_id, pr_number, read_at_ms);
CREATE TRIGGER event_pr_reads_repo BEFORE INSERT ON event_pr_reads
  WHEN NEW.repo_db_id IS NOT (SELECT repo_db_id FROM events WHERE event_key = NEW.event_key)
  BEGIN SELECT RAISE(ABORT, 'a PR read in another repo than its event'); END;
"#,
    // Step 58 (PR #429 follow-up): a PR's body lives in `pr_bodies`, not in
    // the PR row. A body of 30 KB early in the row made each read of a
    // later column walk the body's overflow pages: the list read of 1,000
    // agent PRs took 11.35 ms against 3.57 ms with empty bodies. No row: the
    // body is empty. The search indexes read title and body through the
    // `pr_text` view; triggers on both tables keep them, and they are
    // built again from the moved rows. `pull_requests` deletes its index
    // entry before the delete (`pr_bd`): the cascade removes the body
    // before an AFTER trigger runs.
    r#"
DROP TRIGGER pr_ai; DROP TRIGGER pr_ad; DROP TRIGGER pr_au;
DROP TABLE pr_fts; DROP TABLE pr_trigram;
CREATE TABLE pr_bodies (
  pr_pk INTEGER PRIMARY KEY REFERENCES pull_requests ON DELETE CASCADE,
  body  TEXT NOT NULL CHECK (body <> '')
) STRICT;
INSERT INTO pr_bodies (pr_pk, body) SELECT pk, body FROM pull_requests WHERE body <> '';
ALTER TABLE pull_requests DROP COLUMN body;
CREATE TRIGGER pr_body_stays BEFORE UPDATE OF pr_pk ON pr_bodies
  WHEN NEW.pr_pk IS NOT OLD.pr_pk
  BEGIN SELECT RAISE(ABORT, 'a body moves to another PR'); END;
CREATE VIEW pr_text (pk, title, body) AS
  SELECT p.pk, p.title, coalesce(b.body, '') FROM pull_requests p
  LEFT JOIN pr_bodies b ON b.pr_pk = p.pk;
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
CREATE TRIGGER pr_ai AFTER INSERT ON pull_requests BEGIN
  INSERT INTO pr_fts (rowid, title, body) SELECT pk, title, body FROM pr_text WHERE pk = new.pk;
  INSERT INTO pr_trigram (rowid, title, body) SELECT pk, title, body FROM pr_text WHERE pk = new.pk;
END;
CREATE TRIGGER pr_bd BEFORE DELETE ON pull_requests BEGIN
  INSERT INTO pr_fts (pr_fts, rowid, title, body)
    SELECT 'delete', pk, title, body FROM pr_text WHERE pk = old.pk;
  INSERT INTO pr_trigram (pr_trigram, rowid, title, body)
    SELECT 'delete', pk, title, body FROM pr_text WHERE pk = old.pk;
END;
CREATE TRIGGER pr_au AFTER UPDATE OF title ON pull_requests
  WHEN old.title IS NOT new.title BEGIN
  INSERT INTO pr_fts (pr_fts, rowid, title, body)
    SELECT 'delete', pk, old.title, body FROM pr_text WHERE pk = old.pk;
  INSERT INTO pr_fts (rowid, title, body) SELECT pk, title, body FROM pr_text WHERE pk = new.pk;
  INSERT INTO pr_trigram (pr_trigram, rowid, title, body)
    SELECT 'delete', pk, old.title, body FROM pr_text WHERE pk = old.pk;
  INSERT INTO pr_trigram (rowid, title, body) SELECT pk, title, body FROM pr_text WHERE pk = new.pk;
END;
CREATE TRIGGER pr_body_ai AFTER INSERT ON pr_bodies BEGIN
  INSERT INTO pr_fts (pr_fts, rowid, title, body)
    SELECT 'delete', pk, title, '' FROM pull_requests WHERE pk = new.pr_pk;
  INSERT INTO pr_fts (rowid, title, body)
    SELECT pk, title, new.body FROM pull_requests WHERE pk = new.pr_pk;
  INSERT INTO pr_trigram (pr_trigram, rowid, title, body)
    SELECT 'delete', pk, title, '' FROM pull_requests WHERE pk = new.pr_pk;
  INSERT INTO pr_trigram (rowid, title, body)
    SELECT pk, title, new.body FROM pull_requests WHERE pk = new.pr_pk;
END;
CREATE TRIGGER pr_body_au AFTER UPDATE OF body ON pr_bodies
  WHEN old.body IS NOT new.body BEGIN
  INSERT INTO pr_fts (pr_fts, rowid, title, body)
    SELECT 'delete', pk, title, old.body FROM pull_requests WHERE pk = old.pr_pk;
  INSERT INTO pr_fts (rowid, title, body)
    SELECT pk, title, new.body FROM pull_requests WHERE pk = new.pr_pk;
  INSERT INTO pr_trigram (pr_trigram, rowid, title, body)
    SELECT 'delete', pk, title, old.body FROM pull_requests WHERE pk = old.pr_pk;
  INSERT INTO pr_trigram (rowid, title, body)
    SELECT pk, title, new.body FROM pull_requests WHERE pk = new.pr_pk;
END;
-- A body deleted by its PR's delete finds no PR: `pr_bd` took its terms.
CREATE TRIGGER pr_body_ad AFTER DELETE ON pr_bodies BEGIN
  INSERT INTO pr_fts (pr_fts, rowid, title, body)
    SELECT 'delete', pk, title, old.body FROM pull_requests WHERE pk = old.pr_pk;
  INSERT INTO pr_fts (rowid, title, body)
    SELECT pk, title, '' FROM pull_requests WHERE pk = old.pr_pk;
  INSERT INTO pr_trigram (pr_trigram, rowid, title, body)
    SELECT 'delete', pk, title, old.body FROM pull_requests WHERE pk = old.pr_pk;
  INSERT INTO pr_trigram (rowid, title, body)
    SELECT pk, title, '' FROM pull_requests WHERE pk = old.pr_pk;
END;
INSERT INTO pr_fts (pr_fts) VALUES ('rebuild');
INSERT INTO pr_trigram (pr_trigram) VALUES ('rebuild');
"#,
    // Step 59 (founder report 2026-11-06): a release whose merge base was
    // off the first-parent chain was stored as holding no chain commit. On
    // a repo that cuts releases on their own line and merges them back,
    // that was every release, and its commits showed "unreleased". The
    // next read of releases places each again.
    r#"
UPDATE release_tags SET base_seq = NULL WHERE base_seq = 0;
"#,
    // Step 60 (NEX-281): an activity push with no PR by commit links to
    // the stored PR of its branch. Without this index, each branch read
    // every PR of its repo: 5,000 PRs and 500 branches took about 1 s.
    r#"
CREATE INDEX pr_head_ref ON pull_requests (repo_db_id, head_ref) WHERE head_ref IS NOT NULL;
"#,
    // Step 61: the row's CI state when the detail's checks were stored:
    // '' for none. The preview names those checks while the row shows the
    // same state, and prefetch reads a detail again when it differs: a
    // finished check does not move `updatedAt`. NULL for details stored
    // before (unknown: the time rule decides).
    r#"
ALTER TABLE pr_detail_state ADD COLUMN ci_state TEXT;
"#,
    // Step 62 (NEX-312): the `[changes] repos` that GitHub did not find
    // in the last world sync that looked them up, with the time it looked.
    // A later run without a sync says so; a find removes the row.
    r#"
CREATE TABLE config_repos_not_found (
  full_name     TEXT PRIMARY KEY COLLATE NOCASE CHECK (full_name LIKE '%_/_%'),
  checked_at_ms INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
"#,
    // Step 63 (NEX-334): a stacked PR merges with the layer below as its
    // base, so its landing was stored as a direct push. The next sync maps
    // each landing with no PR again and links the PR whose merge commit
    // it is.
    r#"
DELETE FROM landed_events
  WHERE state = 'done'
    AND event_key IN (SELECT event_key FROM landed_commits WHERE pr_state = 'none');
"#,
    // Step 64 (NEX-335): the runs list gives only a run's newest attempt.
    // `earlier_read`: the attempt whose earlier attempt gic knows the end
    // of, as it stored it or read it once. `jobs`: how many jobs the
    // stored attempt has, read once for a cancelled run: GitHub's rollup
    // does not count a run cancelled before a job started. NULL: not
    // known.
    r#"
ALTER TABLE workflow_runs ADD COLUMN earlier_read INTEGER
  CHECK (earlier_read IS NULL OR (earlier_read >= 2 AND earlier_read <= attempt));
ALTER TABLE workflow_runs ADD COLUMN jobs INTEGER CHECK (jobs IS NULL OR jobs >= 0);
"#,
    // Step 65 (NEX-333): GitHub's rollup of all checks on a landed
    // commit: check runs of every app and commit statuses, not only the
    // push and merge-queue workflows. `rollup_read_ms`: when it was read,
    // NULL: never. `rollup_state`: verbatim (`SUCCESS`, `FAILURE`, …);
    // NULL with a read: no checks. `rollup_failed`: the failed checks the
    // runs do not name, read for that failing state, as a JSON array of
    // `{name, failed}`; NULL: not read.
    r#"
ALTER TABLE landed_commits ADD COLUMN rollup_read_ms INTEGER;
ALTER TABLE landed_commits ADD COLUMN rollup_state TEXT
  CHECK (rollup_state IS NULL OR (rollup_state <> '' AND rollup_read_ms IS NOT NULL));
ALTER TABLE landed_commits ADD COLUMN rollup_failed TEXT
  CHECK (rollup_failed IS NULL
         OR (rollup_state IN ('FAILURE', 'ERROR') AND json_valid(rollup_failed)
             AND json_type(rollup_failed) = 'array'));
"#,
    // Step 66 (NEX-356): `rollup_failed_push`: the push and merge-queue
    // workflows that failed, read with `rollup_failed`, as a JSON array
    // of `{name, failed}`; they name a failure the runs list does not
    // reach. NULL: not read, so a stored `rollup_failed` is read again
    // once. `rollup_missing_ms`: when GitHub last answered that it has
    // no such commit, while no rollup of it is read; it is then asked
    // less often.
    r#"
ALTER TABLE landed_commits ADD COLUMN rollup_failed_push TEXT
  CHECK (rollup_failed_push IS NULL
         OR (rollup_state IN ('FAILURE', 'ERROR') AND json_valid(rollup_failed_push)
             AND json_type(rollup_failed_push) = 'array'));
ALTER TABLE landed_commits ADD COLUMN rollup_missing_ms INTEGER
  CHECK (rollup_missing_ms IS NULL OR rollup_read_ms IS NULL);
"#,
    // Step 67 (NEX-319): a push to a stacked branch was read with no PR:
    // GitHub gives its commit only the PR of the layer below. The next
    // sync reads each push read with no PR again, now also by its
    // branch's PRs. A push with a strike keeps its wait.
    r#"
UPDATE event_pr_reads SET due = 1
  WHERE pr_number IS NULL AND read_at_ms IS NOT NULL AND failures = 0;
"#,
    // Step 68 (NEX-376): an event's actor keeps its account type as
    // GitHub gives it (REST `type`, as GraphQL's `__typename`, NEX-237),
    // for bot or person in Activity. NULL: not known, also for every
    // event stored before.
    r#"
ALTER TABLE events ADD COLUMN actor_kind TEXT
  CHECK (actor_kind IS NULL OR (actor_kind IN ('user', 'bot') AND actor_login IS NOT NULL));
"#,
    // Step 69 (NEX-380): when a landed commit was mapped, as an insertion
    // sequence that is never reused, as `events.seq` (step 9): "new since
    // you looked" in Landed. A commit mapped again keeps its number. The
    // counter `landed_seq` in `meta` only grows. Rows stored before the
    // step take their rowid, as events did: no look at Landed was saved
    // before it, so every later mark is above them, and they are never new.
    r#"
ALTER TABLE landed_commits ADD COLUMN mapped_seq INTEGER
  CHECK (mapped_seq IS NULL OR mapped_seq > 0);
UPDATE landed_commits SET mapped_seq = rowid;
CREATE UNIQUE INDEX landed_mapped_seq ON landed_commits (mapped_seq);
CREATE TRIGGER landed_mapped_seq_required BEFORE INSERT ON landed_commits
  WHEN NEW.mapped_seq IS NULL
BEGIN
  SELECT RAISE(ABORT, 'landed_commits.mapped_seq is required');
END;
CREATE TRIGGER landed_mapped_seq_stays BEFORE UPDATE OF mapped_seq ON landed_commits
  WHEN NEW.mapped_seq IS NOT OLD.mapped_seq
BEGIN
  SELECT RAISE(ABORT, 'landed_commits.mapped_seq does not change');
END;
INSERT INTO meta (key, value)
  VALUES ('landed_seq', CAST((SELECT coalesce(max(rowid), 0) FROM landed_commits) AS TEXT))
  ON CONFLICT (key) DO UPDATE SET value = excluded.value;
"#,
    // Step 70 (NEX-382): the PR's base commit a detail saw (`baseRefOid`):
    // GitHub's commit list follows it, so a commit list read for another
    // base is not confirmed by the detail. NULL: stored before gic read it.
    r#"
ALTER TABLE pr_detail_state ADD COLUMN base_oid TEXT
  CHECK (base_oid IS NULL OR (length(base_oid) IN (40, 64) AND base_oid NOT GLOB '*[^0-9a-f]*'));
"#,
    // Step 71 (NEX-384): a PR's journey. `life_json` gains `journey`: the
    // draft state, the ready, draft and merge-queue events with the
    // host's count, the first approving reviews with theirs, and who
    // merged. A detail stored before has no `journey`: not read yet.
    // `IS` and `coalesce`: a missing key gives NULL, and a CHECK passes
    // on NULL.
    r#"
ALTER TABLE pr_detail_state ADD CONSTRAINT life_journey CHECK (
  life_json IS NULL OR json_type(life_json, '$.journey') IS NULL
  OR (json_type(life_json, '$.journey') IS 'object'
      AND coalesce(json_type(life_json, '$.journey.draft'), '') IN ('true', 'false')
      AND json_type(life_json, '$.journey.items') IS 'array'
      AND json_type(life_json, '$.journey.total') IS 'integer'
      AND json_extract(life_json, '$.journey.total')
          >= json_array_length(life_json, '$.journey.items')
      AND json_type(life_json, '$.journey.approvals') IS 'array'
      AND json_type(life_json, '$.journey.approvals_total') IS 'integer'
      AND json_extract(life_json, '$.journey.approvals_total')
          >= json_array_length(life_json, '$.journey.approvals')
      AND coalesce(json_type(life_json, '$.journey.merged_by'), '') IN ('null', 'object')));
"#,
    // Step 72 (NEX-387): a PR's base drift. The last good read of the
    // base branch's tip and its merge base with the PR's head (GitHub's
    // compare), with GitHub's count of base commits since it and the
    // repo's default branch; and why the last read failed. A failed
    // read keeps the facts read before. The facts are all there or none.
    r#"
CREATE TABLE pr_base_drift (
  pr_pk            INTEGER PRIMARY KEY REFERENCES pull_requests (pk) ON DELETE CASCADE,
  head_oid         TEXT CHECK (head_oid IS NULL OR length(head_oid) IN (40, 64)),
  base_ref         TEXT CHECK (base_ref IS NULL OR base_ref <> ''),
  default_branch   TEXT CHECK (default_branch IS NULL OR default_branch <> ''),
  tip_oid          TEXT CHECK (tip_oid IS NULL OR length(tip_oid) IN (40, 64)),
  tip_at_ms        INTEGER,
  merge_base_oid   TEXT CHECK (merge_base_oid IS NULL OR length(merge_base_oid) IN (40, 64)),
  merge_base_at_ms INTEGER,
  host_commits     INTEGER CHECK (host_commits IS NULL OR host_commits >= 0),
  fetched_at_ms    INTEGER,
  error            TEXT CHECK (error IS NULL OR error <> ''),
  error_at_ms      INTEGER,
  CHECK ((head_oid IS NULL) = (base_ref IS NULL)
     AND (head_oid IS NULL) = (default_branch IS NULL)
     AND (head_oid IS NULL) = (tip_oid IS NULL)
     AND (head_oid IS NULL) = (merge_base_oid IS NULL)
     AND (head_oid IS NULL) = (host_commits IS NULL)
     AND (head_oid IS NULL) = (fetched_at_ms IS NULL)),
  CHECK (tip_at_ms IS NULL OR tip_oid IS NOT NULL),
  CHECK (merge_base_at_ms IS NULL OR merge_base_oid IS NOT NULL),
  CHECK ((error IS NULL) = (error_at_ms IS NULL)),
  CHECK (fetched_at_ms IS NOT NULL OR error IS NOT NULL)
) STRICT;
"#,
    // Step 73 (NEX-410): which read a failure belongs to. A failed
    // compare is for the head and base it asked about: a failure for
    // another head is not shown and does not hold the read of the new
    // head. A failed read of the merged PRs after a good compare is the
    // PRs' own (`prs_error`): the commit facts are fresh. A failure
    // stored before has no head: not shown.
    r#"
ALTER TABLE pr_base_drift ADD COLUMN error_head_oid TEXT
  CHECK (error_head_oid IS NULL OR (error IS NOT NULL AND length(error_head_oid) IN (40, 64)));
ALTER TABLE pr_base_drift ADD COLUMN error_base_ref TEXT
  CHECK (error_base_ref IS NULL OR (error_head_oid IS NOT NULL AND error_base_ref <> ''));
ALTER TABLE pr_base_drift ADD COLUMN prs_error TEXT
  CHECK (prs_error IS NULL OR (prs_error <> '' AND head_oid IS NOT NULL));
ALTER TABLE pr_base_drift ADD COLUMN prs_error_at_ms INTEGER
  CHECK ((prs_error IS NULL) = (prs_error_at_ms IS NULL));
"#,
    // Step 74 (NEX-421, ADR 0034): issues. One row per issue, keyed like
    // `pull_requests`; the node ID is unique among rows not marked moved
    // (a transfer gives the issue a new repo and number, and the old row
    // keeps its last data with `moved_to`). Counts and parts a read did not
    // give are NULL, never 0: `type_known` 0, no sub-issue or dependency
    // summary (a host without them), `parent_json` or `duplicate_of_json`
    // NULL (JSON `null`: none), `fixes_total` NULL (the closing PRs not
    // read). `closer_json`: how a closed issue closed, from its last close
    // event. The body lives in `issue_bodies` (as `pr_bodies`, step 58),
    // the comments and timeline of the last detail read in
    // `issue_comments` and `issue_details`, tab membership in
    // `issue_members`, the viewer's own triage decisions in `issue_triage`
    // (behaviour: NEX-420 step 4). Issue tabs keep their sync in
    // `sync_state` under `issues:<tab key>`.
    r#"
CREATE TABLE issues (
  pk                 INTEGER PRIMARY KEY,
  repo_db_id         INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  number             INTEGER NOT NULL CHECK (number > 0),
  node_id            TEXT NOT NULL CHECK (node_id <> ''),
  title              TEXT NOT NULL,
  state              TEXT NOT NULL CHECK (state IN ('open', 'closed')),
  state_reason       TEXT CHECK (state_reason IN ('COMPLETED', 'NOT_PLANNED', 'DUPLICATE', 'REOPENED')),
  state_reason_known INTEGER NOT NULL CHECK (state_reason_known IN (0, 1)),
  type_known         INTEGER NOT NULL CHECK (type_known IN (0, 1)),
  type_name          TEXT CHECK (type_name IS NULL OR (type_name <> '' AND type_known = 1)),
  author_login       TEXT,
  author_kind        TEXT
    CHECK (author_kind IS NULL OR (author_kind IN ('user', 'bot') AND author_login IS NOT NULL)),
  author_association TEXT NOT NULL CHECK (author_association <> ''),
  labels_json        TEXT NOT NULL
    CHECK (json_valid(labels_json) AND json_type(labels_json) = 'array'),
  labels_total       INTEGER NOT NULL CHECK (labels_total >= json_array_length(labels_json)),
  assignees_json     TEXT NOT NULL
    CHECK (json_valid(assignees_json) AND json_type(assignees_json) = 'array'),
  assignees_total    INTEGER NOT NULL CHECK (assignees_total >= json_array_length(assignees_json)),
  comments_total     INTEGER CHECK (comments_total >= 0),
  thumbs_up          INTEGER CHECK (thumbs_up >= 0),
  sub_total          INTEGER CHECK (sub_total >= 0),
  sub_completed      INTEGER CHECK (sub_completed >= 0 AND sub_completed <= sub_total),
  blocked_by_open    INTEGER CHECK (blocked_by_open >= 0 AND blocked_by_open <= blocked_by_total),
  blocked_by_total   INTEGER CHECK (blocked_by_total >= 0),
  blocking_open      INTEGER CHECK (blocking_open >= 0 AND blocking_open <= blocking_total),
  blocking_total     INTEGER CHECK (blocking_total >= 0),
  parent_json        TEXT CHECK (parent_json IS NULL OR (json_valid(parent_json)
    AND (json_type(parent_json) = 'null'
         OR (json_type(parent_json, '$.repo_db_id') IS 'integer'
             AND json_type(parent_json, '$.full_name') IS 'text'
             AND json_type(parent_json, '$.number') IS 'integer')))),
  duplicate_of_json  TEXT CHECK (duplicate_of_json IS NULL OR (json_valid(duplicate_of_json)
    AND (json_type(duplicate_of_json) = 'null'
         OR (json_type(duplicate_of_json, '$.repo_db_id') IS 'integer'
             AND json_type(duplicate_of_json, '$.full_name') IS 'text'
             AND json_type(duplicate_of_json, '$.number') IS 'integer')))),
  closer_json        TEXT CHECK (closer_json IS NULL OR (json_valid(closer_json)
    AND coalesce(json_extract(closer_json, '$.kind'), '')
        IN ('pr', 'commit', 'no_closer', 'project', 'unknown')
    AND (json_extract(closer_json, '$.kind') IS NOT 'pr'
         OR (json_type(closer_json, '$.pr.repo_db_id') IS 'integer'
             AND json_type(closer_json, '$.pr.full_name') IS 'text'
             AND json_type(closer_json, '$.pr.number') IS 'integer'))
    AND (json_extract(closer_json, '$.kind') IS NOT 'commit'
         OR json_type(closer_json, '$.oid') IS 'text'))),
  created_at_ms      INTEGER NOT NULL,
  updated_at_ms      INTEGER NOT NULL,
  host_updated_at    TEXT NOT NULL,
  closed_at_ms       INTEGER,
  fetched_at_ms      INTEGER NOT NULL,
  fixes_total        INTEGER CHECK (fixes_total >= 0),
  fixes_at_ms        INTEGER,
  moved_to           TEXT CHECK (moved_to IS NULL OR (moved_to GLOB 'issue:*'
    AND moved_to NOT GLOB ('issue:*:' || repo_db_id || ':' || number))),
  last_opened_ms     INTEGER,
  UNIQUE (repo_db_id, number),
  CHECK ((state = 'closed') = (closed_at_ms IS NOT NULL)),
  CHECK (state = 'closed' OR closer_json IS NULL),
  CHECK (state_reason_known = 1 OR state_reason IS NULL),
  CHECK (state_reason IS NULL OR (state = 'open') = (state_reason = 'REOPENED')),
  CHECK ((sub_total IS NULL) = (sub_completed IS NULL)),
  CHECK ((blocked_by_total IS NULL) = (blocked_by_open IS NULL)
     AND (blocked_by_total IS NULL) = (blocking_total IS NULL)
     AND (blocked_by_total IS NULL) = (blocking_open IS NULL)),
  CHECK ((fixes_total IS NULL) = (fixes_at_ms IS NULL))
) STRICT;
CREATE UNIQUE INDEX issues_node ON issues (node_id) WHERE moved_to IS NULL;
CREATE INDEX issues_updated ON issues (updated_at_ms);

CREATE TABLE issue_fixes (
  issue_pk        INTEGER NOT NULL REFERENCES issues (pk) ON DELETE CASCADE,
  position        INTEGER NOT NULL CHECK (position >= 0),
  pr_node_id      TEXT NOT NULL CHECK (pr_node_id <> ''),
  pr_repo_db_id   INTEGER NOT NULL CHECK (pr_repo_db_id > 0),
  pr_full_name    TEXT NOT NULL CHECK (pr_full_name LIKE '%_/_%'),
  pr_number       INTEGER NOT NULL CHECK (pr_number > 0),
  state           TEXT NOT NULL CHECK (state IN ('open', 'closed', 'merged')),
  is_draft        INTEGER NOT NULL CHECK (is_draft IN (0, 1)),
  created_at_ms   INTEGER NOT NULL,
  merged_at_ms    INTEGER,
  merge_oid       TEXT CHECK (merge_oid IS NULL
    OR (length(merge_oid) IN (40, 64) AND merge_oid NOT GLOB '*[^0-9a-f]*')),
  review_decision TEXT CHECK (review_decision IN ('approved', 'changes_requested', 'review_required')),
  review_known    INTEGER NOT NULL CHECK (review_known IN (0, 1)),
  ci_state        TEXT CHECK (ci_state IN ('success', 'failure', 'pending', 'error', 'expected')),
  ci_known        INTEGER NOT NULL CHECK (ci_known IN (0, 1)),
  author_login    TEXT,
  author_kind     TEXT
    CHECK (author_kind IS NULL OR (author_kind IN ('user', 'bot') AND author_login IS NOT NULL)),
  PRIMARY KEY (issue_pk, position),
  UNIQUE (issue_pk, pr_node_id),
  CHECK ((state = 'merged') = (merged_at_ms IS NOT NULL)),
  CHECK (state = 'merged' OR merge_oid IS NULL),
  CHECK (review_known = 1 OR review_decision IS NULL),
  CHECK (ci_known = 1 OR ci_state IS NULL)
) STRICT, WITHOUT ROWID;
-- A fix row only within a read of the closing PRs, and not beyond the
-- host's count of them, when written and when moved.
CREATE TRIGGER issue_fixes_read BEFORE INSERT ON issue_fixes
  WHEN coalesce(NEW.position >= (SELECT fixes_total FROM issues WHERE pk = NEW.issue_pk), 1)
  BEGIN SELECT RAISE(ABORT, 'a fix PR outside the read of the closing PRs'); END;
CREATE TRIGGER issue_fixes_moved BEFORE UPDATE OF issue_pk, position ON issue_fixes
  WHEN coalesce(NEW.position >= (SELECT fixes_total FROM issues WHERE pk = NEW.issue_pk), 1)
  BEGIN SELECT RAISE(ABORT, 'a fix PR outside the read of the closing PRs'); END;

CREATE TABLE issue_bodies (
  issue_pk INTEGER PRIMARY KEY REFERENCES issues (pk) ON DELETE CASCADE,
  body     TEXT NOT NULL CHECK (body <> '')
) STRICT;
CREATE TRIGGER issue_body_stays BEFORE UPDATE OF issue_pk ON issue_bodies
  WHEN NEW.issue_pk IS NOT OLD.issue_pk
  BEGIN SELECT RAISE(ABORT, 'a body moves to another issue'); END;
CREATE VIEW issue_text (pk, title, body) AS
  SELECT i.pk, i.title, coalesce(b.body, '') FROM issues i
  LEFT JOIN issue_bodies b ON b.issue_pk = i.pk;
CREATE VIRTUAL TABLE issue_fts USING fts5 (
  title, body,
  content = 'issue_text', content_rowid = 'pk',
  tokenize = "unicode61 remove_diacritics 2",
  prefix = '2 3'
);
CREATE VIRTUAL TABLE issue_trigram USING fts5 (
  title, body,
  content = 'issue_text', content_rowid = 'pk',
  tokenize = "trigram remove_diacritics 1"
);
CREATE TRIGGER issue_ai AFTER INSERT ON issues BEGIN
  INSERT INTO issue_fts (rowid, title, body) SELECT pk, title, body FROM issue_text WHERE pk = new.pk;
  INSERT INTO issue_trigram (rowid, title, body) SELECT pk, title, body FROM issue_text WHERE pk = new.pk;
END;
CREATE TRIGGER issue_bd BEFORE DELETE ON issues BEGIN
  INSERT INTO issue_fts (issue_fts, rowid, title, body)
    SELECT 'delete', pk, title, body FROM issue_text WHERE pk = old.pk;
  INSERT INTO issue_trigram (issue_trigram, rowid, title, body)
    SELECT 'delete', pk, title, body FROM issue_text WHERE pk = old.pk;
END;
CREATE TRIGGER issue_au AFTER UPDATE OF title ON issues
  WHEN old.title IS NOT new.title BEGIN
  INSERT INTO issue_fts (issue_fts, rowid, title, body)
    SELECT 'delete', pk, old.title, body FROM issue_text WHERE pk = old.pk;
  INSERT INTO issue_fts (rowid, title, body) SELECT pk, title, body FROM issue_text WHERE pk = new.pk;
  INSERT INTO issue_trigram (issue_trigram, rowid, title, body)
    SELECT 'delete', pk, old.title, body FROM issue_text WHERE pk = old.pk;
  INSERT INTO issue_trigram (rowid, title, body) SELECT pk, title, body FROM issue_text WHERE pk = new.pk;
END;
CREATE TRIGGER issue_body_ai AFTER INSERT ON issue_bodies BEGIN
  INSERT INTO issue_fts (issue_fts, rowid, title, body)
    SELECT 'delete', pk, title, '' FROM issues WHERE pk = new.issue_pk;
  INSERT INTO issue_fts (rowid, title, body)
    SELECT pk, title, new.body FROM issues WHERE pk = new.issue_pk;
  INSERT INTO issue_trigram (issue_trigram, rowid, title, body)
    SELECT 'delete', pk, title, '' FROM issues WHERE pk = new.issue_pk;
  INSERT INTO issue_trigram (rowid, title, body)
    SELECT pk, title, new.body FROM issues WHERE pk = new.issue_pk;
END;
CREATE TRIGGER issue_body_au AFTER UPDATE OF body ON issue_bodies
  WHEN old.body IS NOT new.body BEGIN
  INSERT INTO issue_fts (issue_fts, rowid, title, body)
    SELECT 'delete', pk, title, old.body FROM issues WHERE pk = old.issue_pk;
  INSERT INTO issue_fts (rowid, title, body)
    SELECT pk, title, new.body FROM issues WHERE pk = new.issue_pk;
  INSERT INTO issue_trigram (issue_trigram, rowid, title, body)
    SELECT 'delete', pk, title, old.body FROM issues WHERE pk = old.issue_pk;
  INSERT INTO issue_trigram (rowid, title, body)
    SELECT pk, title, new.body FROM issues WHERE pk = new.issue_pk;
END;
-- A body deleted by its issue's delete finds no issue: `issue_bd` took
-- its terms.
CREATE TRIGGER issue_body_ad AFTER DELETE ON issue_bodies BEGIN
  INSERT INTO issue_fts (issue_fts, rowid, title, body)
    SELECT 'delete', pk, title, old.body FROM issues WHERE pk = old.issue_pk;
  INSERT INTO issue_fts (rowid, title, body)
    SELECT pk, title, '' FROM issues WHERE pk = old.issue_pk;
  INSERT INTO issue_trigram (issue_trigram, rowid, title, body)
    SELECT 'delete', pk, title, old.body FROM issues WHERE pk = old.issue_pk;
  INSERT INTO issue_trigram (rowid, title, body)
    SELECT pk, title, '' FROM issues WHERE pk = old.issue_pk;
END;

CREATE TABLE issue_details (
  issue_pk       INTEGER PRIMARY KEY REFERENCES issues (pk) ON DELETE CASCADE,
  fetched_at_ms  INTEGER NOT NULL,
  comments_total INTEGER NOT NULL CHECK (comments_total >= 0),
  older          INTEGER NOT NULL CHECK (older IN (0, 1)),
  timeline_json  TEXT NOT NULL CHECK (json_valid(timeline_json)
    AND json_type(timeline_json, '$.total') IS 'integer'
    AND json_type(timeline_json, '$.items') IS 'array'
    AND json_extract(timeline_json, '$.total') >= json_array_length(timeline_json, '$.items'))
) STRICT;

CREATE TABLE issue_comments (
  comment_pk         INTEGER PRIMARY KEY,
  issue_pk           INTEGER NOT NULL REFERENCES issue_details (issue_pk) ON DELETE CASCADE,
  node_id            TEXT NOT NULL CHECK (node_id <> ''),
  author_login       TEXT,
  author_kind        TEXT
    CHECK (author_kind IS NULL OR (author_kind IN ('user', 'bot') AND author_login IS NOT NULL)),
  author_association TEXT NOT NULL CHECK (author_association <> ''),
  body               TEXT NOT NULL,
  created_at_ms      INTEGER NOT NULL,
  updated_at_ms      INTEGER NOT NULL,
  is_minimized       INTEGER NOT NULL CHECK (is_minimized IN (0, 1)),
  minimized_reason   TEXT CHECK (minimized_reason IS NULL OR is_minimized = 1),
  UNIQUE (issue_pk, node_id)
) STRICT;
CREATE INDEX issue_comments_time ON issue_comments (issue_pk, created_at_ms);
CREATE VIRTUAL TABLE issue_comment_fts USING fts5 (
  body,
  content = 'issue_comments', content_rowid = 'comment_pk',
  tokenize = "unicode61 remove_diacritics 2",
  prefix = '2 3'
);
CREATE VIRTUAL TABLE issue_comment_trigram USING fts5 (
  body,
  content = 'issue_comments', content_rowid = 'comment_pk',
  tokenize = "trigram remove_diacritics 1"
);
CREATE TRIGGER issue_comment_ai AFTER INSERT ON issue_comments BEGIN
  INSERT INTO issue_comment_fts (rowid, body) VALUES (new.comment_pk, new.body);
  INSERT INTO issue_comment_trigram (rowid, body) VALUES (new.comment_pk, new.body);
END;
CREATE TRIGGER issue_comment_ad AFTER DELETE ON issue_comments BEGIN
  INSERT INTO issue_comment_fts (issue_comment_fts, rowid, body)
    VALUES ('delete', old.comment_pk, old.body);
  INSERT INTO issue_comment_trigram (issue_comment_trigram, rowid, body)
    VALUES ('delete', old.comment_pk, old.body);
END;
CREATE TRIGGER issue_comment_au AFTER UPDATE OF body ON issue_comments
  WHEN old.body IS NOT new.body BEGIN
  INSERT INTO issue_comment_fts (issue_comment_fts, rowid, body)
    VALUES ('delete', old.comment_pk, old.body);
  INSERT INTO issue_comment_fts (rowid, body) VALUES (new.comment_pk, new.body);
  INSERT INTO issue_comment_trigram (issue_comment_trigram, rowid, body)
    VALUES ('delete', old.comment_pk, old.body);
  INSERT INTO issue_comment_trigram (rowid, body) VALUES (new.comment_pk, new.body);
END;

CREATE TABLE issue_members (
  tab_key       TEXT NOT NULL CHECK (tab_key <> ''),
  issue_pk      INTEGER NOT NULL REFERENCES issues (pk) ON DELETE CASCADE,
  first_seen_ms INTEGER NOT NULL,
  last_seen_ms  INTEGER NOT NULL CHECK (last_seen_ms >= first_seen_ms),
  PRIMARY KEY (tab_key, issue_pk)
) STRICT, WITHOUT ROWID;
CREATE INDEX issue_members_issue ON issue_members (issue_pk);

CREATE TABLE issue_triage (
  issue_id      TEXT NOT NULL CHECK (issue_id GLOB 'issue:*'),
  kind          TEXT NOT NULL CHECK (kind IN ('snooze', 'staged')),
  seq           INTEGER NOT NULL UNIQUE CHECK (seq > 0),
  decided_at_ms INTEGER NOT NULL,
  until_ms      INTEGER,
  fingerprint   TEXT CHECK (fingerprint IS NULL OR fingerprint <> ''),
  writes_json   TEXT CHECK (writes_json IS NULL OR (json_valid(writes_json)
    AND json_type(writes_json) = 'array' AND json_array_length(writes_json) > 0)),
  PRIMARY KEY (issue_id, kind),
  CHECK ((kind = 'snooze') = (until_ms IS NOT NULL)),
  CHECK ((kind = 'staged') = (writes_json IS NOT NULL))
) STRICT, WITHOUT ROWID;
"#,
    // Step 75 (NEX-318): when GitHub sent a review comment
    // (`publishedAt`). A comment of a review is drafted first
    // (`created_at_ms`), and others see it only when the review is sent:
    // "new" compares this time. NULL: not sent (the viewer's pending
    // review), or stored before this step; the reader then takes
    // `created_at_ms`, as before. No CHECK against `created_at_ms`:
    // GitHub's `publishedAt` can be the earlier one
    // (rust-lang/rust#166005: 1 s; Project-Tick/MeshMC#9: 11 min).
    r#"
ALTER TABLE review_comments ADD COLUMN published_at_ms INTEGER;
"#,
    // Step 76 (NEX-401, NEX-428): a base change's branch names, as
    // GitHub gives them (`previousRefName` and `currentRefName` by hand,
    // `oldBase` and `newBase` when GitHub changed the base itself): host
    // text, for the x-ray's base change line. Only a base change has
    // them. NULL: not known, also for every event stored before; the
    // next read of the commits stores them. `automatic`: GitHub changed
    // the base itself; every event stored before is one by hand, as gic
    // did not ask for the other.
    r#"
ALTER TABLE pr_timeline_events ADD COLUMN from_ref TEXT
  CHECK (from_ref IS NULL OR (kind = 'base_change' AND from_ref <> ''));
ALTER TABLE pr_timeline_events ADD COLUMN to_ref TEXT
  CHECK (to_ref IS NULL OR (kind = 'base_change' AND to_ref <> ''));
ALTER TABLE pr_timeline_events ADD COLUMN automatic INTEGER NOT NULL DEFAULT 0
  CHECK (automatic = 0 OR (automatic = 1 AND kind = 'base_change'));
"#,
    // Step 77 (NEX-406): a check run's workflow run attempt (1 for the
    // first run), and what the check says it found: a check run's output
    // title or a commit status's description, verbatim. NULL: GitHub gave
    // none, or the check was stored before this step.
    r#"
ALTER TABLE pr_checks ADD COLUMN attempt INTEGER
  CHECK (attempt IS NULL OR (attempt >= 1 AND kind = 'run'));
ALTER TABLE pr_checks ADD COLUMN description TEXT;
"#,
    // Step 78 (NEX-424): the Triage tab. `triage_repos`: what the last
    // read of a repo's triage facts said (the viewer's permission
    // verbatim, NULL when GitHub gave none; who may open issues, NULL on
    // a host without it; the first 100 labels and GitHub's count; the
    // issue types, NULL on a host without them). `issue_triage_facts`:
    // one issue's who-spoke facts from the last triage read (the newest
    // comments without text, the text of the newest three, the newest
    // triage events, GitHub's pending suggestions, NULL on a host
    // without them, what the viewer may do). `issue_triage_asked`: gic
    // sent a "needs info" decision (rule 2's local state). The issues
    // themselves and their membership (`triage:<repo_db_id>`) use the
    // tables of step 74; staged decisions and snoozes `issue_triage`.
    // `issue_triage` takes a third kind, `sending` (review of #610): a
    // decision the send claimed before its first write. It leaves when
    // the send ends; one left after a crash or a quit may have gone out,
    // and is never sent again by itself. SQLite cannot change a CHECK:
    // the table is built again, with every row.
    r#"
CREATE TABLE issue_triage_new (
  issue_id      TEXT NOT NULL CHECK (issue_id GLOB 'issue:*'),
  kind          TEXT NOT NULL CHECK (kind IN ('snooze', 'staged', 'sending')),
  seq           INTEGER NOT NULL UNIQUE CHECK (seq > 0),
  decided_at_ms INTEGER NOT NULL,
  until_ms      INTEGER,
  fingerprint   TEXT CHECK (fingerprint IS NULL OR fingerprint <> ''),
  writes_json   TEXT CHECK (writes_json IS NULL OR (json_valid(writes_json)
    AND json_type(writes_json) = 'array' AND json_array_length(writes_json) > 0)),
  PRIMARY KEY (issue_id, kind),
  CHECK ((kind = 'snooze') = (until_ms IS NOT NULL)),
  CHECK ((kind IN ('staged', 'sending')) = (writes_json IS NOT NULL))
) STRICT, WITHOUT ROWID;
INSERT INTO issue_triage_new (issue_id, kind, seq, decided_at_ms, until_ms, fingerprint,
                              writes_json)
  SELECT issue_id, kind, seq, decided_at_ms, until_ms, fingerprint, writes_json
  FROM issue_triage;
DROP TABLE issue_triage;
ALTER TABLE issue_triage_new RENAME TO issue_triage;

CREATE TABLE triage_repos (
  repo_db_id      INTEGER PRIMARY KEY REFERENCES repos ON DELETE CASCADE,
  fetched_at_ms   INTEGER NOT NULL,
  permission      TEXT CHECK (permission IS NULL OR permission <> ''),
  has_issues      INTEGER NOT NULL CHECK (has_issues IN (0, 1)),
  archived        INTEGER NOT NULL CHECK (archived IN (0, 1)),
  creation_policy TEXT CHECK (creation_policy IS NULL OR creation_policy <> ''),
  labels_json     TEXT NOT NULL
    CHECK (json_valid(labels_json) AND json_type(labels_json) = 'array'),
  labels_total    INTEGER NOT NULL CHECK (labels_total >= json_array_length(labels_json)),
  types_json      TEXT
    CHECK (types_json IS NULL OR (json_valid(types_json) AND json_type(types_json) = 'array'))
) STRICT;

CREATE TABLE issue_triage_facts (
  issue_pk         INTEGER PRIMARY KEY REFERENCES issues (pk) ON DELETE CASCADE,
  fetched_at_ms    INTEGER NOT NULL,
  said_json        TEXT NOT NULL
    CHECK (json_valid(said_json) AND json_type(said_json) = 'array'),
  comments_total   INTEGER NOT NULL CHECK (comments_total >= json_array_length(said_json)),
  recent_json      TEXT NOT NULL
    CHECK (json_valid(recent_json) AND json_type(recent_json) = 'array'
           AND json_array_length(recent_json) <= json_array_length(said_json)),
  acts_json        TEXT NOT NULL
    CHECK (json_valid(acts_json) AND json_type(acts_json) = 'array'),
  acts_total       INTEGER NOT NULL CHECK (acts_total >= json_array_length(acts_json)),
  suggestions_json TEXT CHECK (suggestions_json IS NULL
    OR (json_valid(suggestions_json) AND json_type(suggestions_json) = 'array')),
  can_json         TEXT NOT NULL
    CHECK (json_valid(can_json) AND json_type(can_json) = 'object'),
  locked           INTEGER NOT NULL CHECK (locked IN (0, 1))
) STRICT;

CREATE TABLE issue_triage_asked (
  issue_id    TEXT PRIMARY KEY CHECK (issue_id GLOB 'issue:*'),
  asked_at_ms INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
"#,
    // Step 79 (NEX-423): the issue view. `issue_fixes.title`: the closing
    // PR's title at the read, host text; NULL: stored before this step.
    // `issue_related`: what the last read of an issue's links named, its
    // sub-issues and the issues that block it, each as GitHub's count and
    // the issues read (`{total, items}`, items as `parent_json`); the
    // issues themselves are rows of `issues`. `blocked_json` NULL: not
    // read (a host without issue dependencies).
    r#"
ALTER TABLE issue_fixes ADD COLUMN title TEXT;

CREATE TABLE issue_related (
  issue_pk      INTEGER PRIMARY KEY REFERENCES issues (pk) ON DELETE CASCADE,
  fetched_at_ms INTEGER NOT NULL,
  subs_json     TEXT NOT NULL CHECK (json_valid(subs_json)
    AND json_type(subs_json, '$.total') IS 'integer'
    AND json_type(subs_json, '$.items') IS 'array'
    AND json_extract(subs_json, '$.total') >= json_array_length(subs_json, '$.items')),
  blocked_json  TEXT CHECK (blocked_json IS NULL OR (json_valid(blocked_json)
    AND json_type(blocked_json, '$.total') IS 'integer'
    AND json_type(blocked_json, '$.items') IS 'array'
    AND json_extract(blocked_json, '$.total') >= json_array_length(blocked_json, '$.items')))
) STRICT;
"#,
    // Step 80 (NEX-426): an issue's fields. `fields_json`: the issue
    // fields set on it as one read gave them (`{total, items}`, items as
    // `issues::IssueField`), host text. NULL: not read (GitHub Enterprise
    // Server, or a row stored before this step).
    // `issue_details.updated_ms`: the issue's `updatedAt` as the detail
    // read saw it (host time), so `:next` knows whether its comments are
    // the newest. NULL: stored before this step.
    r#"
ALTER TABLE issue_details ADD COLUMN updated_ms INTEGER;
ALTER TABLE issues ADD COLUMN fields_json TEXT CHECK (fields_json IS NULL OR (json_valid(fields_json)
  AND json_type(fields_json, '$.total') IS 'integer'
  AND json_type(fields_json, '$.items') IS 'array'
  AND json_extract(fields_json, '$.total') >= json_array_length(fields_json, '$.items')));
"#,
    // Step 81 (#613, NEX-420): the issues a landed PR closes, read by the
    // landed sync for Landed's release heads and `closes #n`. One row per
    // PR (repo, number). `kind`: `read`, a merged PR's links; `not_merged`
    // and `gone` (GitHub found no PR of that number): no links to read,
    // so they stay not known and are not read again. `updated_ms`: the
    // PR's `updatedAt` the read saw (host time), NULL only for `gone`;
    // `read_ms`: when the read started (gic's clock). `issues_json`:
    // `[["owner/name", number], ...]`, host text, in the host's order.
    // `more`: the PR closes more issues than read, or an organization
    // kept one from the token. `landed_pr_closes_failed`: a read that
    // failed for a reason the same query meets again, a strike each
    // (`events::FAILED_AGAIN`). The landed prune drops the rows of a PR
    // no landed commit names.
    r#"
CREATE TABLE landed_pr_closes (
  repo_db_id  INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  pr_number   INTEGER NOT NULL CHECK (pr_number > 0),
  kind        TEXT NOT NULL CHECK (kind IN ('read', 'not_merged', 'gone')),
  updated_ms  INTEGER CHECK (updated_ms > 0),
  read_ms     INTEGER NOT NULL CHECK (read_ms > 0),
  more        INTEGER NOT NULL CHECK (more IN (0, 1)),
  -- An array of [text, integer > 0]; SQLite's CHECK cannot read every
  -- element, so the first stands for the shape.
  issues_json TEXT NOT NULL CHECK (json_valid(issues_json)
    AND json_type(issues_json) IS 'array'
    AND (json_array_length(issues_json) = 0
         OR (json_array_length(issues_json, '$[0]') = 2
             AND json_type(issues_json, '$[0][0]') IS 'text'
             AND json_type(issues_json, '$[0][1]') IS 'integer'
             AND json_extract(issues_json, '$[0][1]') > 0))),
  CHECK ((kind = 'gone') = (updated_ms IS NULL)),
  CHECK (kind = 'read' OR (more = 0 AND issues_json = '[]')),
  PRIMARY KEY (repo_db_id, pr_number)
) STRICT, WITHOUT ROWID;

CREATE TABLE landed_pr_closes_failed (
  repo_db_id   INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  pr_number    INTEGER NOT NULL CHECK (pr_number > 0),
  failures     INTEGER NOT NULL CHECK (failures > 0),
  failed_at_ms INTEGER NOT NULL CHECK (failed_at_ms > 0),
  PRIMARY KEY (repo_db_id, pr_number)
) STRICT, WITHOUT ROWID;
"#,
    // Step 82 (NEX-427): the commits that left a PR at a base change.
    // `pr_version_reads.base_ref`: the base branch's name at the read
    // (`baseRefName`), host text; NULL: not known (GitHub gave none, or
    // stored before this step). A `pr_base_change_reads` row says that
    // gic read the PR's whole commit list under one head before and
    // after the base change `event_id` (GitHub's node ID), on two
    // different base commits, on the branches the change names, and
    // that this base change was the only new timeline event between
    // them.
    // `pr_base_change_left` holds the commits of the list before that
    // the list after lacks, in the order of the list before. A read row
    // with no commits: none left. No read row: not known. Rows are
    // written once and never changed: a later read of the list does not
    // touch them, and they go with the PR.
    r#"
ALTER TABLE pr_version_reads ADD COLUMN base_ref TEXT CHECK (base_ref IS NULL OR base_ref <> '');

CREATE TABLE pr_base_change_reads (
  pr_pk         INTEGER NOT NULL REFERENCES pull_requests (pk) ON DELETE CASCADE,
  event_id      TEXT NOT NULL CHECK (event_id <> ''),
  head_oid      TEXT NOT NULL
                CHECK (length(head_oid) IN (40, 64) AND head_oid NOT GLOB '*[^0-9a-f]*'),
  from_base_oid TEXT NOT NULL
                CHECK (length(from_base_oid) IN (40, 64) AND from_base_oid NOT GLOB '*[^0-9a-f]*'),
  to_base_oid   TEXT NOT NULL
                CHECK (length(to_base_oid) IN (40, 64) AND to_base_oid NOT GLOB '*[^0-9a-f]*'),
  fetched_at_ms INTEGER NOT NULL CHECK (fetched_at_ms > 0),
  CHECK (from_base_oid <> to_base_oid),
  PRIMARY KEY (pr_pk, event_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE pr_base_change_left (
  pr_pk    INTEGER NOT NULL,
  event_id TEXT NOT NULL,
  position INTEGER NOT NULL CHECK (position >= 0),
  oid      TEXT NOT NULL CHECK (length(oid) IN (40, 64) AND oid NOT GLOB '*[^0-9a-f]*'),
  PRIMARY KEY (pr_pk, event_id, position),
  UNIQUE (pr_pk, event_id, oid),
  FOREIGN KEY (pr_pk, event_id) REFERENCES pr_base_change_reads (pr_pk, event_id)
    ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

CREATE TRIGGER pr_base_change_reads_stay BEFORE UPDATE ON pr_base_change_reads BEGIN
  SELECT RAISE(ABORT, 'a base change read is written once');
END;
CREATE TRIGGER pr_base_change_left_stays BEFORE UPDATE ON pr_base_change_left BEGIN
  SELECT RAISE(ABORT, 'a commit that left is written once');
END;
"#,
    // Step 83 (NEX-372): what a PR's words say about the account,
    // written with the detail, so `:next` reads no whole conversation.
    // `asks_json`: `{me, state, first, newest, by}`. `me`: the login the
    // rule ran for. `state`: `asked` (a word names `@me` after my last
    // word), `no`, or `cut` (a list GitHub cut holds no word of mine).
    // `first` and `newest`: when the first and the newest asking word
    // were written (host times); `by`: who asked, `[{author, kind}]`,
    // host text. Only `asked` has them. NULL: the reviews' text was not
    // read (a read from before NEX-372); `:next` reads the PR again.
    r#"
ALTER TABLE pr_detail_state ADD COLUMN asks_json TEXT CHECK (asks_json IS NULL OR (
  json_valid(asks_json)
  AND json_type(asks_json, '$.me') IS 'text'
  AND json_extract(asks_json, '$.state') IN ('asked', 'no', 'cut')
  AND (json_extract(asks_json, '$.state') = 'asked') = (
    json_type(asks_json, '$.first') IS 'integer'
    AND json_type(asks_json, '$.newest') IS 'integer'
    AND json_type(asks_json, '$.by') IS 'array'
    AND json_array_length(asks_json, '$.by') > 0
  )
  AND (json_extract(asks_json, '$.state') <> 'asked'
       OR json_extract(asks_json, '$.first') <= json_extract(asks_json, '$.newest'))));
"#,
    // Step 84 (NEX-378): two partial indexes for the landed window's
    // counts on a busy cache. `runs_failed`: each commit's failed runs,
    // for `failed_ci` (most runs pass, and the count read every run's
    // row). `events_landings`: each repo's landing events by branch and
    // time, for the landing events the sync has not mapped (the count
    // read every event of the window). SQLite uses a partial index only
    // when the query's WHERE holds its condition word for word: keep
    // `failed_ci` and `landed::LANDING_KINDS` in step with these
    // (`the_window_counts_use_their_partial_indexes`). `IF NOT EXISTS`:
    // a test that sets `user_version` back runs the step again.
    r#"
CREATE INDEX IF NOT EXISTS runs_failed ON workflow_runs (repo_db_id, head_sha)
  WHERE conclusion IN ('failure', 'timed_out', 'startup_failure');
CREATE INDEX IF NOT EXISTS events_landings ON events (repo_db_id, git_ref, occurred_at_ms)
  WHERE kind IN ('push', 'pr_merge', 'merge_queue_merge', 'force_push');
"#,
    // Step 85 (NEX-396): the database ID of the app that made a check
    // run (`checkSuite.app.databaseId`), so `ci failures` tells two
    // apps' checks of one name apart. The ID, not the name: an app's
    // name and slug change when it is renamed. NULL: a commit status,
    // GitHub gave no app, or the check was stored before this step; such
    // a check matches by its name alone.
    r#"
ALTER TABLE pr_checks ADD COLUMN app_id INTEGER
  CHECK (app_id IS NULL OR (app_id > 0 AND kind = 'run'));
ALTER TABLE check_history ADD COLUMN app_id INTEGER
  CHECK (app_id IS NULL OR app_id > 0);
"#,
    // Step 86 (#634): GitHub's `isRequired` of a check for its PR: 1
    // must pass before the PR can merge, 0 need not. NULL: not asked (a
    // background batch read, which has no single PR to ask for), or
    // stored before this step; `merge` then matches the base's rules.
    r#"
ALTER TABLE pr_checks ADD COLUMN is_required INTEGER
  CHECK (is_required IS NULL OR is_required IN (0, 1));
"#,
    // Step 87 (#645): what a read of an issue's state alone said, after a
    // triage read that did not return it. `sync_ms`: when that read of
    // the repo started; `read_ms`: when the state was read. `open` and
    // `closed` with the host's `updatedAt`; `gone`: the host has no such
    // issue in this repo; `left`: a whole read of the repo's open issues
    // did not return it. It holds until a newer read of the issue.
    // `issue_triage_facts.updated_ms`: the `updatedAt` the facts' read
    // saw, so a later one says the facts are old. NULL: not known (stored
    // before this step, and the row was read again since).
    r#"
ALTER TABLE issue_triage_facts ADD COLUMN updated_ms INTEGER
  CHECK (updated_ms IS NULL OR updated_ms > 0);
UPDATE issue_triage_facts SET updated_ms =
  (SELECT i.updated_at_ms FROM issues i
   WHERE i.pk = issue_pk AND i.fetched_at_ms = issue_triage_facts.fetched_at_ms
     AND i.updated_at_ms > 0);

CREATE TABLE issue_state_reads (
  issue_pk        INTEGER PRIMARY KEY REFERENCES issues (pk) ON DELETE CASCADE,
  sync_ms         INTEGER NOT NULL CHECK (sync_ms > 0),
  read_ms         INTEGER NOT NULL CHECK (read_ms > 0),
  state           TEXT NOT NULL CHECK (state IN ('open', 'closed', 'gone', 'left')),
  host_updated_ms INTEGER CHECK (host_updated_ms > 0),
  CHECK ((state IN ('open', 'closed')) = (host_updated_ms IS NOT NULL))
) STRICT;
"#,
    // Step 88 (#661): a PR's state read alone, by node ID, after it left
    // its sections. `state_read_ms`: the start of the last such read
    // whose answer is stored. NULL: none; the state is the fetch's. Not
    // `fetched_at_ms`: the other facts stay as old as they were.
    // `state_next_ms`: not asked again before then, whatever the answer
    // was. `state_fetched`: what the stored fetch said, while the state
    // is another one; NULL: the fetch said `state`. The index is of the
    // PRs the pass reads, next first: merged is final.
    r#"
ALTER TABLE pull_requests ADD COLUMN state_read_ms INTEGER
  CHECK (state_read_ms IS NULL OR state_read_ms > 0);
ALTER TABLE pull_requests ADD COLUMN state_next_ms INTEGER
  CHECK (state_next_ms IS NULL OR state_next_ms > 0);
ALTER TABLE pull_requests ADD COLUMN state_fetched TEXT
  CHECK (state_fetched IS NULL
         OR (state_fetched IN ('open', 'closed') AND state_fetched <> state));
CREATE INDEX pr_state_due ON pull_requests (state_next_ms, fetched_at_ms DESC)
  WHERE state <> 'merged';
"#,
    // Step 89 (NEX-304): the failed jobs of a run's stored attempt, as a
    // JSON array of `rerun::JobInfo` in the host's order, host text. Only
    // of an attempt that ended, with its job count in `jobs`: they do not
    // change. `[]`: none failed. NULL: not read. A new attempt sets it to
    // NULL.
    r#"
ALTER TABLE workflow_runs ADD COLUMN failed_jobs TEXT
  CHECK (failed_jobs IS NULL
         OR (status = 'completed' AND jobs IS NOT NULL AND json_valid(failed_jobs)
             AND json_type(failed_jobs) = 'array'));
"#,
    // Step 90 (#662): the commit each commit of the stored chain reverts,
    // from its message, as step 14 for landings. `reverts_known` 0: not
    // read; 2: not read, and the host's repo has no such commit. The walk
    // reads the message of every first parent, also of one no event landed (an event GitHub never sent, the commits below a
    // force push's tip): without these columns each was a gap. Rows from
    // before take their landing's. `main_chain_unread`: the gaps of a
    // repo. `landed_reverts_unread`: the repos with a landing whose revert
    // link was not read, asked by every landed read.
    r#"
ALTER TABLE main_chain ADD COLUMN reverts_known INTEGER NOT NULL DEFAULT 0
  CHECK (reverts_known IN (0, 1, 2));
ALTER TABLE main_chain ADD COLUMN reverts_oid TEXT
  CHECK (reverts_oid IS NULL
         OR (reverts_known = 1 AND length(reverts_oid) IN (40, 64)
             AND reverts_oid NOT GLOB '*[^0-9a-f]*'));
UPDATE main_chain SET reverts_known = 1, reverts_oid = c.reverts_oid
  FROM landed_commits c
  WHERE c.repo_db_id = main_chain.repo_db_id AND c.oid = main_chain.oid
    AND c.reverts_known = 1;
CREATE INDEX main_chain_unread ON main_chain (repo_db_id, seq)
  WHERE reverts_known <> 1;
CREATE INDEX main_chain_reverts ON main_chain (repo_db_id, reverts_oid)
  WHERE reverts_oid IS NOT NULL;
CREATE INDEX landed_reverts_unread ON landed_commits (repo_db_id)
  WHERE reverts_known = 0;
"#,
    // Step 91 (#663): what the two stored runs lists say. `*_since_ms` is
    // the newest read's own start; `*_kept_ms` where the list as stored
    // starts, when that read is one list with the older runs (never above
    // its own start); `*_read_ms` when the list last answered, also that
    // it did not change.
    r#"
ALTER TABLE landed_sync ADD COLUMN push_kept_ms INTEGER
  CHECK (push_kept_ms IS NULL
         OR (push_since_ms IS NOT NULL AND push_kept_ms <= push_since_ms));
ALTER TABLE landed_sync ADD COLUMN queue_kept_ms INTEGER
  CHECK (queue_kept_ms IS NULL
         OR (queue_since_ms IS NOT NULL AND queue_kept_ms <= queue_since_ms));
ALTER TABLE landed_sync ADD COLUMN push_read_ms INTEGER;
ALTER TABLE landed_sync ADD COLUMN queue_read_ms INTEGER;
"#,
    // Step 92 (#722): the passing runs of each check name of a repo, for
    // the medians of the checks view. Without it the read walked every
    // history row of the repo by the primary key (23,906 rows of a real
    // cache: 406,361 VM steps, 133,787 with it). It holds every column
    // the read needs, so the read does not go to the table. SQLite uses a
    // partial index only when the query holds its condition word for
    // word: keep `read::CHECK_MEDIANS_SQL` in step with it.
    r#"
CREATE INDEX IF NOT EXISTS check_history_ok ON check_history
  (repo_db_id, name, completed_at_ms, started_at_ms, workflow, app_id, head_oid)
  WHERE conclusion = 'SUCCESS';
"#,
    // Step 93 (#676): the viewer's own review that is not sent yet
    // (GitHub's PENDING review: only its writer sees it), as the detail
    // read saw it. A JSON array of at most one `{id, comments, created,
    // updated}`: the review's node ID, its comment count, and GitHub's
    // `createdAt` and `updatedAt`. `[]`: the viewer has none. NULL: not
    // asked (a detail stored before this step, or a read that did not
    // ask), which is not "none". `IS` and `coalesce`: a missing key gives
    // NULL, and a CHECK passes on NULL.
    r#"
ALTER TABLE pr_detail_state ADD COLUMN pending_review_json TEXT CHECK (
  pending_review_json IS NULL OR (
    json_valid(pending_review_json)
    AND json_type(pending_review_json) IS 'array'
    AND json_array_length(pending_review_json) <= 1
    AND (json_array_length(pending_review_json) = 0 OR (
      json_type(pending_review_json, '$[0].id') IS 'text'
      AND length(json_extract(pending_review_json, '$[0].id')) > 0
      AND json_type(pending_review_json, '$[0].comments') IS 'integer'
      AND json_extract(pending_review_json, '$[0].comments') >= 0
      AND json_type(pending_review_json, '$[0].created') IS 'integer'
      AND json_extract(pending_review_json, '$[0].created') > 0
      AND json_type(pending_review_json, '$[0].updated') IS 'integer'
      AND json_extract(pending_review_json, '$[0].updated') > 0))));
"#,
    // Step 94 (#766): the head commit of each closing PR, from the same
    // answer as its rollup. An approval check of that head that found the
    // same rollup then answers for it, however old (`read::linked_ci`).
    // NULL: not read (a row stored before this step), never a guess. The
    // links of `:next` (`issue_links.links_json`) keep it as `head` in each
    // PR, checked when read (`links::from_stored`).
    r#"
ALTER TABLE issue_fixes ADD COLUMN head_oid TEXT CHECK (head_oid IS NULL
  OR (length(head_oid) IN (40, 64) AND head_oid NOT GLOB '*[^0-9a-f]*'));
"#,
    // Step 95 (#676): an issue's status (GitHub's `Issue.status`, a
    // preview on github.com and GHE.com), as one read gave it.
    // `status_json`: `{"name", "category"}`, host text: the status's name
    // and its category's key, verbatim. JSON `null`: GitHub names none.
    // NULL: not read (a GitHub Enterprise Server, a status gic could not
    // read, or a row stored before this step), which is not "none".
    r#"
ALTER TABLE issues ADD COLUMN status_json TEXT CHECK (status_json IS NULL OR (
  json_valid(status_json) AND (json_type(status_json) IS 'null' OR (
    json_type(status_json) IS 'object'
    AND json_type(status_json, '$.name') IS 'text'
    AND length(json_extract(status_json, '$.name')) > 0
    AND json_type(status_json, '$.category') IS 'text'
    AND length(json_extract(status_json, '$.category')) > 0))));
"#,
    // Step 96 (#676): a person reviewed a landed commit's PR, read with
    // its other facts. 1: a review by a person who is not the author; 0:
    // every review is a bot's or the author's own, all of them read. NULL:
    // not known (a row stored before this step, or more reviews than one
    // read holds), never "no".
    r#"
ALTER TABLE landed_commits ADD COLUMN pr_person_reviewed INTEGER CHECK (pr_person_reviewed IS NULL
  OR (pr_person_reviewed IN (0, 1) AND pr_title IS NOT NULL));
"#,
    // Step 97 (#831): the commits that one commit reverts, when its
    // message names two or more whole IDs (a squash of several reverts).
    // Its own row then says `reverts_known = 1` and `reverts_oid` NULL,
    // and each ID is a row here: one table for landings, one for the
    // chain, as the two `reverts_oid` columns. A row of one ID keeps it
    // in `reverts_oid`, as before. Rows stored before this step stay as
    // they are: such a commit was stored not known (0, or 2 on the
    // chain), and a not-known row stays not known. The triggers keep
    // the rows here only under a parent that says "read, see the list".
    r#"
CREATE TABLE landed_revert_targets (
  repo_db_id INTEGER NOT NULL,
  oid        TEXT NOT NULL,
  target_oid TEXT NOT NULL CHECK (length(target_oid) IN (40, 64)
                                  AND target_oid NOT GLOB '*[^0-9a-f]*'),
  PRIMARY KEY (repo_db_id, oid, target_oid),
  FOREIGN KEY (repo_db_id, oid) REFERENCES landed_commits ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE TABLE chain_revert_targets (
  repo_db_id INTEGER NOT NULL,
  oid        TEXT NOT NULL,
  target_oid TEXT NOT NULL CHECK (length(target_oid) IN (40, 64)
                                  AND target_oid NOT GLOB '*[^0-9a-f]*'),
  PRIMARY KEY (repo_db_id, oid, target_oid),
  FOREIGN KEY (repo_db_id, oid) REFERENCES main_chain ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE TRIGGER landed_revert_targets_read BEFORE INSERT ON landed_revert_targets
WHEN NOT EXISTS (SELECT 1 FROM landed_commits
                 WHERE repo_db_id = new.repo_db_id AND oid = new.oid
                   AND reverts_known = 1 AND reverts_oid IS NULL)
BEGIN SELECT RAISE(ABORT, 'revert targets need a read landing with no single target'); END;
CREATE TRIGGER chain_revert_targets_read BEFORE INSERT ON chain_revert_targets
WHEN NOT EXISTS (SELECT 1 FROM main_chain
                 WHERE repo_db_id = new.repo_db_id AND oid = new.oid
                   AND reverts_known = 1 AND reverts_oid IS NULL)
BEGIN SELECT RAISE(ABORT, 'revert targets need a read chain row with no single target'); END;
CREATE TRIGGER landed_revert_targets_go AFTER UPDATE OF reverts_known, reverts_oid ON landed_commits
WHEN new.reverts_known <> 1 OR new.reverts_oid IS NOT NULL
BEGIN
  DELETE FROM landed_revert_targets WHERE repo_db_id = new.repo_db_id AND oid = new.oid;
END;
CREATE TRIGGER chain_revert_targets_go AFTER UPDATE OF reverts_known, reverts_oid ON main_chain
WHEN new.reverts_known <> 1 OR new.reverts_oid IS NOT NULL
BEGIN
  DELETE FROM chain_revert_targets WHERE repo_db_id = new.repo_db_id AND oid = new.oid;
END;
"#,
    // Step 98 (NEX-440): a run's first attempt, as gic first saw it. A
    // re-run replaces `started_at_ms`, `updated_at_ms` and the conclusion
    // with the new attempt's; these stay. `first_started_ms`: attempt 1's
    // start. `first_ended_ms` and `first_conclusion`: its end and how it
    // ended, both or neither. NULL: not known (gic first saw a later
    // attempt, or attempt 1 had not started or ended when gic last saw
    // it). A row stored at attempt 1 before this step holds attempt 1's
    // own times: it takes them. A row at a later attempt does not.
    r#"
ALTER TABLE workflow_runs ADD COLUMN first_started_ms INTEGER;
ALTER TABLE workflow_runs ADD COLUMN first_ended_ms INTEGER;
ALTER TABLE workflow_runs ADD COLUMN first_conclusion TEXT
  CHECK ((first_conclusion IS NULL) = (first_ended_ms IS NULL)
         AND (first_conclusion IS NULL OR first_conclusion <> ''));
UPDATE workflow_runs SET
  first_started_ms = started_at_ms,
  first_ended_ms = CASE WHEN status = 'completed' AND conclusion IS NOT NULL
                        THEN updated_at_ms END,
  first_conclusion = CASE WHEN status = 'completed' AND updated_at_ms IS NOT NULL
                          THEN conclusion END
  WHERE attempt = 1;
"#,
    // Step 99 (#865): each repo's landed rows by PR number, for a PR's
    // landing (`read::pr_landing`, which the Following read asks for each
    // merged PR it shows). Without it the read walked every landed row of
    // the repo by the key: 2,270 rows of a real cache, about 0.25 ms a
    // PR. SQLite uses the partial index only when the query holds its
    // condition word for word: keep `read::PR_LANDING_FILTER` in step
    // with it (`a_landing_is_read_by_its_indexes`). `IF NOT EXISTS`: a
    // test that sets `user_version` back runs the step again.
    r#"
CREATE INDEX IF NOT EXISTS landed_by_pr ON landed_commits (repo_db_id, pr_number)
  WHERE pr_state = 'pr';
"#,
    // Step 100 (NEX-438, ADR 0036): the event log of what is followed.
    // Derived state: a rebuild drops it (it is not in `KEPT`), and the
    // first pass after it is a silent baseline. `changes`: one row per
    // followed change, by its key (`follows::Key` as text), with when its
    // log began, its last standing and review decision (`standing_json`),
    // when a pass last wrote it (`passed_ms`: on a change, else at most
    // daily), and `gone_ms`: when a pass did not find it (muted,
    // unfollowed, or past the read cap of twice the limit, left unread;
    // a row the limit holds out after it was read is found); NULL: the
    // last pass found it. A change
    // that comes back begins again, with a silent baseline. An event is a
    // fact of a change that one pass found and no pass before it, or a
    // change of its review decision. `pr`: the PR it is about, the change
    // itself or an issue's fix. `(key, pr, kind, subject)` is unique, so
    // the same facts twice, or two processes at once, make one event.
    // `seq` is never reused (AUTOINCREMENT) while the cache lives: a
    // reader's cursor stays valid until the rows before it are pruned. A
    // rebuild starts it again, so a cursor names its cache too. `silent`:
    // found by a baseline, or with a host time before the log began: it
    // is no news. Times: the host's when it gave one, and when gic saw it.
    r#"
CREATE TABLE changes (
  key               TEXT PRIMARY KEY CHECK (key GLOB 'pr:*' OR key GLOB 'issue:*'),
  began_ms          INTEGER NOT NULL,
  passed_ms         INTEGER NOT NULL CHECK (passed_ms >= began_ms),
  standing_json     TEXT CHECK (standing_json IS NULL OR json_valid(standing_json)),
  gone_ms           INTEGER
) STRICT, WITHOUT ROWID;
CREATE TABLE change_events (
  seq        INTEGER PRIMARY KEY AUTOINCREMENT,
  key        TEXT NOT NULL REFERENCES changes ON DELETE CASCADE,
  pr         TEXT NOT NULL CHECK (pr GLOB 'pr:*'),
  kind       TEXT NOT NULL CHECK (kind IN ('opened', 'ready', 'approved',
               'changes_requested', 'checks_failed', 'checks_passed', 'queued',
               'left_queue', 'merged', 'closed', 'main_passed', 'main_failed',
               'reverted', 'released')),
  subject    TEXT NOT NULL CHECK (subject <> ''),
  host_ms    INTEGER,
  seen_ms    INTEGER NOT NULL,
  silent     INTEGER NOT NULL CHECK (silent IN (0, 1)),
  UNIQUE (key, pr, kind, subject)
) STRICT;
"#,
    // Step 101 (NEX-440): Shipped's census, one at a time, stored whole.
    // `census`: its window and when it was read. `census_searches`: per
    // search (merged, closed, created in the window, open from before it)
    // GitHub's count, the rows read, and the rows hidden from the token.
    // `census_prs`: each PR once, with the searches that listed it, and
    // whether its labels were read whole. Labels and branch names are
    // host text.
    r#"
CREATE TABLE census (
  only       INTEGER PRIMARY KEY CHECK (only = 1),
  days       INTEGER NOT NULL CHECK (days IN (7, 30, 90)),
  from_ms    INTEGER NOT NULL,
  to_ms      INTEGER NOT NULL CHECK (to_ms > from_ms),
  read_at_ms INTEGER NOT NULL
) STRICT;
CREATE TABLE census_searches (
  kind   TEXT PRIMARY KEY CHECK (kind IN ('merged', 'closed', 'created', 'open_before')),
  total  INTEGER NOT NULL CHECK (total >= 0),
  read   INTEGER NOT NULL CHECK (read >= 0),
  hidden INTEGER NOT NULL CHECK (hidden >= 0)
) STRICT;
CREATE TABLE census_prs (
  repo_db_id    INTEGER NOT NULL REFERENCES repos ON DELETE CASCADE,
  number        INTEGER NOT NULL CHECK (number > 0),
  node_id       TEXT NOT NULL CHECK (node_id <> ''),
  url           TEXT NOT NULL CHECK (url <> ''),
  state         TEXT NOT NULL CHECK (state IN ('open', 'closed', 'merged')),
  is_draft      INTEGER NOT NULL CHECK (is_draft IN (0, 1)),
  created_at_ms INTEGER NOT NULL,
  merged_at_ms  INTEGER CHECK ((merged_at_ms IS NOT NULL) = (state = 'merged')),
  closed_at_ms  INTEGER,
  head_ref      TEXT CHECK (head_ref IS NULL OR head_ref <> ''),
  base_ref      TEXT CHECK (base_ref IS NULL OR base_ref <> ''),
  merge_oid     TEXT CHECK (merge_oid IS NULL
    OR (length(merge_oid) IN (40, 64) AND merge_oid NOT GLOB '*[^0-9a-f]*')),
  labels_json   TEXT NOT NULL CHECK (json_valid(labels_json) AND json_type(labels_json) = 'array'),
  in_merged     INTEGER NOT NULL CHECK (in_merged IN (0, 1)),
  in_closed     INTEGER NOT NULL CHECK (in_closed IN (0, 1)),
  in_created    INTEGER NOT NULL CHECK (in_created IN (0, 1)),
  in_open_before INTEGER NOT NULL CHECK (in_open_before IN (0, 1)),
  labels_whole  INTEGER NOT NULL CHECK (labels_whole IN (0, 1)),
  CHECK (in_merged + in_closed + in_created + in_open_before > 0),
  CHECK (in_merged = 0 OR state = 'merged'),
  PRIMARY KEY (repo_db_id, number)
) STRICT, WITHOUT ROWID;
"#,
    // Step 102 (#891): the review wait in place (`review_wait`). One
    // background read per repo, at most daily: the newest 100 PRs merged
    // into `branch` in the 30 days before the read, each with its
    // creation, its first ready and draft events (`switches_json`: kind
    // `ready` or `draft`, `at_ms`) and its first reviews (`reviews_json`:
    // login, kind, state, at_ms), with how many GitHub holds of each
    // (fewer listed: cut). `review_wait_reads`: the repo's last read.
    // `read_ms`: when it started. `whole`: it read every page with no
    // error, and `from_ms`..`to_ms` is the window it covered. A failed or
    // partial read keeps the PRs and the window of the read before but
    // sets `whole` to 0 with its `error`: no number from part of a
    // window. A whole read replaces the repo's PRs. The daily prune drops
    // PRs merged over 30 days ago and moves `from_ms` up with them.
    r#"
CREATE TABLE review_wait_reads (
  repo_db_id  INTEGER PRIMARY KEY REFERENCES repos ON DELETE CASCADE,
  branch      TEXT NOT NULL CHECK (branch <> ''),
  read_ms     INTEGER NOT NULL,
  whole       INTEGER NOT NULL CHECK (whole IN (0, 1)),
  from_ms     INTEGER,
  to_ms       INTEGER,
  error       TEXT CHECK (error IS NULL OR error <> ''),
  CHECK ((from_ms IS NULL) = (to_ms IS NULL) AND (to_ms IS NULL OR to_ms >= from_ms)),
  CHECK ((whole = 1) = (error IS NULL)),
  CHECK (whole = 0 OR from_ms IS NOT NULL)
) STRICT;
CREATE TABLE review_wait_prs (
  repo_db_id     INTEGER NOT NULL REFERENCES review_wait_reads ON DELETE CASCADE,
  number         INTEGER NOT NULL CHECK (number > 0),
  created_at_ms  INTEGER NOT NULL,
  merged_at_ms   INTEGER NOT NULL,
  author_login   TEXT CHECK (author_login <> ''),
  switches_json  TEXT NOT NULL
                 CHECK (json_valid(switches_json) AND json_type(switches_json) = 'array'),
  switches_total INTEGER NOT NULL CHECK (switches_total >= json_array_length(switches_json)),
  reviews_json   TEXT NOT NULL
                 CHECK (json_valid(reviews_json) AND json_type(reviews_json) = 'array'),
  reviews_total  INTEGER NOT NULL CHECK (reviews_total >= json_array_length(reviews_json)),
  PRIMARY KEY (repo_db_id, number)
) STRICT;
CREATE INDEX review_wait_prs_time ON review_wait_prs (repo_db_id, merged_at_ms);
"#,
    // Step 103 (#904): a prerelease is a stop on the way.
    // `tags_only_prereleases`: the last read of releases came to the end
    // of the repo's list, and each release with a version in it is a
    // prerelease (`TagList::only_prereleases`); NULL: not read since this
    // step. `change_events` takes the kind `prereleased`: SQLite cannot
    // change a CHECK, so the table is made again with its rows and its
    // sequence (a reader's cursor stays valid). `release_tags.latest`:
    // GitHub marks the release Latest, so it is stable whatever its name
    // (founder 2026-12-05); a row stored before this step says 0 until
    // the next read of releases. `meta.prereleases_from_ms`: when a cache
    // with a `released` event took this step. An event stored before it
    // followed the old rule, where the first release that held a change
    // was its release, a prerelease too (`follow_pass` reads it).
    r#"
ALTER TABLE landed_sync ADD COLUMN tags_only_prereleases INTEGER
  CHECK (tags_only_prereleases IS NULL
    OR (tags_only_prereleases IN (0, 1) AND tags_source IS NOT NULL));
ALTER TABLE release_tags ADD COLUMN latest INTEGER NOT NULL DEFAULT 0
  CHECK (latest IN (0, 1));
INSERT INTO meta (key, value)
  SELECT 'prereleases_from_ms', CAST(CAST(unixepoch('subsec') * 1000 AS INTEGER) AS TEXT)
  WHERE EXISTS (SELECT 1 FROM change_events WHERE kind = 'released')
  ON CONFLICT (key) DO NOTHING;
CREATE TABLE change_events_new (
  seq        INTEGER PRIMARY KEY AUTOINCREMENT,
  key        TEXT NOT NULL REFERENCES changes ON DELETE CASCADE,
  pr         TEXT NOT NULL CHECK (pr GLOB 'pr:*'),
  kind       TEXT NOT NULL CHECK (kind IN ('opened', 'ready', 'approved',
               'changes_requested', 'checks_failed', 'checks_passed', 'queued',
               'left_queue', 'merged', 'closed', 'main_passed', 'main_failed',
               'reverted', 'prereleased', 'released')),
  subject    TEXT NOT NULL CHECK (subject <> ''),
  host_ms    INTEGER,
  seen_ms    INTEGER NOT NULL,
  silent     INTEGER NOT NULL CHECK (silent IN (0, 1)),
  UNIQUE (key, pr, kind, subject)
) STRICT;
INSERT INTO change_events_new (seq, key, pr, kind, subject, host_ms, seen_ms, silent)
  SELECT seq, key, pr, kind, subject, host_ms, seen_ms, silent FROM change_events;
DELETE FROM sqlite_sequence WHERE name = 'change_events_new';
INSERT INTO sqlite_sequence (name, seq)
  SELECT 'change_events_new', seq FROM sqlite_sequence WHERE name = 'change_events';
DROP TABLE change_events;
ALTER TABLE change_events_new RENAME TO change_events;
"#,
    // Step 104 (#905): the checks outside the push runs that passed in a
    // landing's rollup, `[{name, checks}]`: by app, workflow or status as
    // `rollup_failed` names them, with the checks of each that ran and
    // passed; read with its contexts. A check outside the push runs that
    // failed is green again only where a later rollup names it as passed
    // with each check that failed: a rollup that passed alone does not
    // say that the check ran there. NULL: not read. A rollup read with a
    // new state, or one that did not pass, sets it to NULL, as
    // `rollup_failed`.
    r#"
ALTER TABLE landed_commits ADD COLUMN rollup_passed TEXT
  CHECK (rollup_passed IS NULL OR (rollup_read_ms IS NOT NULL
         AND json_valid(rollup_passed) AND json_type(rollup_passed) = 'array'));
"#,
    // Step 105 (#908): a quiet default branch. `tip_at_ms`: the commit
    // time of the default branch's tip, as the host said it, read by a
    // landed sync that found no landing to map in reach. `tip_read_ms`:
    // when that sync started; the tip is read again a day later. Both
    // NULL: not read, or a later sync read the history (its tip time is
    // then old). CHECKs keep them NULL until the branch is known, and
    // set or NULL together.
    r#"
ALTER TABLE landed_sync ADD COLUMN tip_at_ms INTEGER
  CHECK (tip_at_ms IS NULL OR branch IS NOT NULL);
ALTER TABLE landed_sync ADD COLUMN tip_read_ms INTEGER
  CHECK ((tip_read_ms IS NULL) = (tip_at_ms IS NULL));
"#,
    // Step 106 (#928): whether auto-merge is on, with the other details:
    // the list and the detail both ask, so it ages with the newest read
    // that asked. It keeps the head it was read for and the start of its
    // read, as `mergeable` does (step 33); a fetch that did not ask keeps
    // it. NULL: not read. `auto_merge_enabled_ms` is GitHub's `enabledAt`
    // (NULL: it gave none). `follow_read_ms` is when the world sync last
    // claimed the PR's detail read as a followed PR that no list reads:
    // its caps count these claims, each world sync, through
    // `pr_follow_read`, which holds only the claimed rows.
    r#"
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
"#,
    // Step 107 (#900): the claim of a followed issue's read. When the
    // world sync last claimed the read of the issue's closing PRs, as a
    // followed issue that no read stored within the hour; its caps count
    // these claims, each world sync, through `issue_follow_read`, which
    // holds only the claimed rows. NULL: never claimed.
    r#"
ALTER TABLE issues ADD COLUMN follow_read_ms INTEGER
  CHECK (follow_read_ms IS NULL OR follow_read_ms >= 0);
CREATE INDEX issue_follow_read ON issues (follow_read_ms)
  WHERE follow_read_ms IS NOT NULL;
"#,
    // Step 108 (#931): facts an answer did not give whole. `labels_whole`
    // 0: the stored labels are not every label (no list, a `null` label,
    // or fewer than `totalCount`), so a missing label is not known; a
    // stored list from before the step was taken whole. `read_ms`: the start of the last read that wrote
    // the Viewed marks, which orders the reads; `fetched_at_ms` is then
    // the age of the oldest mark, as a cut read of the same head keeps
    // the marks it did not read. NULL: stored before the step, when
    // `fetched_at_ms` was both.
    r#"
ALTER TABLE pull_requests ADD COLUMN labels_whole INTEGER NOT NULL DEFAULT 1
  CHECK (labels_whole IN (0, 1));
ALTER TABLE pr_viewed ADD COLUMN read_ms INTEGER;
"#,
    // Step 109 (#879): the release rhythm counts the starts of release
    // lines, back as far as the read went for them, whatever their age.
    // `release_tags` now also holds releases published before the reach
    // (from `tags_complete_from_ms`). `branch_point`, only for such a
    // stable release whose name is not semver: the commits of the default
    // branch it holds (the tip's count less GitHub's `aheadBy`). Never on
    // a moving tag or a release GitHub flags as a prerelease (unless it is
    // Latest). `line_known`, only with a branch point: 1 when it is after
    // the start of the part of the list read whole, so its line started
    // there; 0 when not. NULL: not read (every other release, every row
    // stored before this step, and a read that failed).
    r#"
ALTER TABLE release_tags ADD COLUMN branch_point INTEGER
  CHECK (branch_point IS NULL
         OR (branch_point >= 0 AND moving = 0 AND (prerelease = 0 OR latest = 1)));
ALTER TABLE release_tags ADD COLUMN line_known INTEGER
  CHECK (line_known IS NULL OR (line_known IN (0, 1) AND branch_point IS NOT NULL));
"#,
    // Step 110 (#1016): the newest tag that looks like a release of the
    // repo and has none (`landed::bare_tag`), from the last good read of
    // releases: its name, its commit and its commit's time, all or none.
    // A commit it may hold is never "not released". NULL: none, or not
    // read since this step.
    r#"
ALTER TABLE landed_sync ADD COLUMN bare_tag TEXT
  CHECK (bare_tag IS NULL OR (bare_tag <> '' AND tags_source IS 'releases'));
ALTER TABLE landed_sync ADD COLUMN bare_tag_oid TEXT
  CHECK ((bare_tag_oid IS NULL) = (bare_tag IS NULL)
         AND (bare_tag_oid IS NULL
              OR (length(bare_tag_oid) IN (40, 64) AND bare_tag_oid NOT GLOB '*[^0-9a-f]*')));
ALTER TABLE landed_sync ADD COLUMN bare_tag_ms INTEGER
  CHECK ((bare_tag_ms IS NULL) = (bare_tag IS NULL));
"#,
    // Step 111 (#1017): the force pushes alone, for `REWRITES_SQL`. A
    // busy repo has thousands of pushes in 90 days and few of these.
    r#"
CREATE INDEX IF NOT EXISTS events_force_pushes ON events (repo_db_id, git_ref, occurred_at_ms)
  WHERE kind = 'force_push';
"#,
    // Step 112 (#1018): the attempt of a cancelled run whose jobs GitHub
    // answered with 404: the run is deleted, and is not asked again.
    r#"
ALTER TABLE workflow_runs ADD COLUMN jobs_gone_attempt INTEGER
  CHECK (jobs_gone_attempt IS NULL OR jobs_gone_attempt >= 1);
"#,
    // Step 113 (#1028): a release published before the reach (31 days)
    // lost its place and was stored as holding no chain commit. A landing
    // from before the reach was then shown in the next release.
    r#"
UPDATE release_tags SET base_seq = NULL
  WHERE base_seq = 0
    AND at_ms < (SELECT s.tags_success_ms - 2678400000 FROM landed_sync s
                 WHERE s.repo_db_id = release_tags.repo_db_id);
"#,
    // Step 114: the tie of a PR's author to the repo, as GitHub
    // said it for that PR (`authorAssociation`, verbatim). NULL: not
    // known (every row stored before this step), never "trusted". It is
    // the PR's, not the login's: a login can go to another person.
    r#"
ALTER TABLE pull_requests ADD COLUMN author_association TEXT
  CHECK (author_association <> '');
ALTER TABLE landed_commits ADD COLUMN pr_author_association TEXT
  CHECK (pr_author_association IS NULL
         OR (pr_author_association <> '' AND pr_title IS NOT NULL));
"#,
    // Step 115: the first release that held each landed commit,
    // as gic last placed it. The chain and the list of releases reach
    // back about 30 days and a landing stays for 90: past the reach its
    // release was not known any more. `stable_*`: its first stable
    // release, beside a prerelease that came first. `reverted_by`: the
    // commit that reverts it after that release, which can be a chain
    // commit with no landing; `revert_known` 0: not known whether one does.
    r#"
CREATE TABLE IF NOT EXISTS kept_releases (
  repo_db_id INTEGER NOT NULL,
  oid        TEXT NOT NULL,
  name       TEXT NOT NULL CHECK (name <> ''),
  commit_oid TEXT NOT NULL CHECK (length(commit_oid) IN (40, 64)),
  at_ms      INTEGER NOT NULL,
  prerelease INTEGER NOT NULL CHECK (prerelease IN (0, 1)),
  published  INTEGER NOT NULL CHECK (published IN (0, 1)),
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
"#,
    // Step 116: a revert that names its PR, or only the title of what it
    // reverts, is asked from the host (rule 117). Before, the first was
    // stored as not known for good, and the second as "reverts nothing".
    // Both read as not known until a sync reads the chain again. A
    // landing that left the chain keeps what it had: no sync reads it.
    r#"
UPDATE main_chain SET reverts_known = 0 WHERE reverts_known = 2;
UPDATE main_chain SET reverts_known = 0
  WHERE reverts_known = 1 AND reverts_oid IS NULL
    AND EXISTS (SELECT 1 FROM landed_commits c
                WHERE c.repo_db_id = main_chain.repo_db_id AND c.oid = main_chain.oid
                  AND c.headline LIKE 'revert%')
    AND NOT EXISTS (SELECT 1 FROM chain_revert_targets t
                    WHERE t.repo_db_id = main_chain.repo_db_id AND t.oid = main_chain.oid);
UPDATE landed_commits SET reverts_known = 0
  WHERE reverts_known = 1 AND reverts_oid IS NULL AND headline LIKE 'revert%'
    AND EXISTS (SELECT 1 FROM main_chain m
                WHERE m.repo_db_id = landed_commits.repo_db_id AND m.oid = landed_commits.oid
                  AND m.reverts_known = 0);
"#,
    // Step 117: what the age of a run proves of a repo's CI history where
    // the token may not read the setting (rule 118). Each such repo is
    // asked at the next sync, not up to a day later.
    r#"
ALTER TABLE repos ADD COLUMN ci_kept_days INTEGER
  CHECK (ci_kept_days IS NULL
         OR (ci_kept_days BETWEEN 1 AND 400
             AND ci_retention_days IS NULL AND ci_retention_checked_ms IS NOT NULL));
UPDATE repos SET ci_retention_checked_ms = NULL WHERE ci_retention_days IS NULL;
"#,
    // Step 118: when the host was asked which PR put a chain commit on the
    // branch that no event landed (rule 119).
    r#"
ALTER TABLE main_chain ADD COLUMN missed_asked_ms INTEGER;
"#,
    // Step 119: what the host's counts of a failed rollup's checks say
    // while its failed checks are not read by name (rule 120).
    r#"
ALTER TABLE landed_commits ADD COLUMN rollup_counted TEXT
  CHECK (rollup_counted IS NULL
         OR (rollup_state IS NOT NULL AND rollup_state IN ('FAILURE', 'ERROR')
             AND rollup_failed IS NULL
             AND rollup_counted IN ('failed', 'cancelled', 'unclear')));
"#,
    // Step 120: a PR closed by the commit that landed it was stored as a
    // direct push (rule 121). The next sync maps each landing with no PR
    // again, as step 63 did.
    r#"
DELETE FROM landed_events
  WHERE state = 'done'
    AND event_key IN (SELECT event_key FROM landed_commits WHERE pr_state = 'none');
"#,
    // Step 121: the first release of a merged PR that Landed does not hold
    // (rule 122).
    r#"
CREATE TABLE pr_first_release (
  pr_pk      INTEGER PRIMARY KEY REFERENCES pull_requests (pk) ON DELETE CASCADE,
  merge_oid  TEXT NOT NULL
             CHECK (length(merge_oid) IN (40, 64) AND merge_oid NOT GLOB '*[^0-9a-f]*'),
  answer     TEXT NOT NULL CHECK (answer IN ('released', 'not_yet', 'no_releases', 'not_known')),
  tag        TEXT CHECK (tag <> ''),
  tag_at_ms  INTEGER,
  tag_is_pre INTEGER NOT NULL DEFAULT 0 CHECK (tag_is_pre IN (0, 1)),
  pre_tag    TEXT CHECK (pre_tag <> ''),
  pre_at_ms  INTEGER,
  read_at_ms INTEGER NOT NULL,
  CHECK ((tag IS NOT NULL) = (answer = 'released')),
  CHECK (tag_at_ms IS NULL OR tag IS NOT NULL),
  CHECK (tag_is_pre = 0 OR (tag IS NOT NULL AND pre_tag IS NULL)),
  CHECK (pre_tag IS NULL OR answer IN ('released', 'not_yet')),
  CHECK (pre_at_ms IS NULL OR pre_tag IS NOT NULL)
) STRICT;
"#,
];

/// Outcome of looking at an existing file's version.
#[derive(Debug, PartialEq, Eq)]
pub enum Fit {
    /// Empty or older: migrate forward.
    Migrate,
    /// Written by an incompatible version: delete and start again.
    Rebuild,
}

pub fn check_fit(conn: &Connection) -> Result<Fit> {
    let applied = user_version(conn)?;
    if applied == 0 {
        return Ok(Fit::Migrate);
    }
    if applied > STEPS.len() {
        return Ok(Fit::Rebuild);
    }
    let version: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'cache_version'",
            [],
            |r| r.get(0),
        )
        .or_else(none_if_missing)
        .map_err(|e| Error::cache("read cache version", e))?;
    Ok(if version.as_deref() == Some(CACHE_VERSION) {
        Fit::Migrate
    } else {
        Fit::Rebuild
    })
}

/// True when every step is applied and the file carries this version.
pub fn is_current(conn: &Connection) -> Result<bool> {
    Ok(user_version(conn)? == STEPS.len() && check_fit(conn)? == Fit::Migrate)
}

/// Apply pending steps and check foreign keys, in one transaction: a
/// broken reference rolls the steps back, so the next open tries again
/// (an open skips a current cache, NEX-216). The applied steps are read
/// inside the write lock: another process can migrate the file while
/// this one waits for the lock, and a step must not run twice. Nothing
/// else writes the file until this transaction ends.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin migration", e))?;
    let applied = user_version(&tx)?;
    if applied >= STEPS.len() {
        return tx.commit().map_err(|e| Error::cache("end migration", e));
    }
    // An upgrade blocks the start once: step 58 took 1.7 s for 1,000
    // PRs of 30 KB.
    tracing::info!(from = applied, to = STEPS.len(), "upgrading the cache");
    let start = std::time::Instant::now();
    apply(&tx, applied)?;
    check_foreign_keys(&tx)?;
    tx.commit()
        .map_err(|e| Error::cache("commit migration", e))?;
    tracing::info!(
        to = STEPS.len(),
        ms = start.elapsed().as_millis() as u64,
        "upgraded the cache"
    );
    Ok(())
}

/// Empty the file in place and create this version's schema, in one
/// transaction (NEX-108). Never delete the file: another process may have
/// it open and would keep reading and writing the unlinked old one. Other
/// connections see the old cache or the new, empty one, never a gap.
/// `secure_delete` (set on every connection) zeroes the freed pages.
/// `seal` writes into the same transaction (the owner). `keep` keeps the
/// viewer's own triage decisions, which no sync can read again (#645): only
/// for the same host and user.
pub fn rebuild(
    conn: &mut Connection,
    keep: bool,
    seal: impl FnOnce(&Connection) -> Result<()>,
) -> Result<()> {
    // Tables go in any order, with no cascade: references are off for this
    // connection (they cannot change inside a transaction) and checked
    // after the commit, when every table is new and empty.
    conn.pragma_update(None, "foreign_keys", false)
        .map_err(|e| Error::cache("pause foreign keys", e))?;
    let result = rebuild_in(conn, keep, seal);
    conn.pragma_update(None, "foreign_keys", true)
        .map_err(|e| Error::cache("resume foreign keys", e))?;
    result?;
    check_foreign_keys(conn)
}

/// The viewer's own decisions (#645): the tables that a rebuild keeps, with
/// their columns. They name issues by their stable ID, never by a `pk`.
const KEPT: [(&str, &str); 2] = [
    (
        "issue_triage",
        "issue_id, kind, seq, decided_at_ms, until_ms, fingerprint, writes_json",
    ),
    ("issue_triage_asked", "issue_id, asked_at_ms"),
];

/// The rows of the tables in `KEPT`. A table that the old schema lacks has
/// none. Rows this build cannot read stay behind, and the log says so: they
/// must not stop gic from starting.
fn kept_rows(conn: &Connection) -> Vec<(usize, Vec<rusqlite::types::Value>)> {
    let mut out = Vec::new();
    for (table, (name, columns)) in KEPT.iter().enumerate() {
        let rows = (|| {
            let there: bool = conn.query_row(
                "SELECT count(*) > 0 FROM sqlite_schema WHERE type = 'table' AND name = ?1",
                [name],
                |r| r.get(0),
            )?;
            if !there {
                return Ok(Vec::new());
            }
            let mut stmt = conn.prepare(&format!("SELECT {columns} FROM {name}"))?;
            let n = stmt.column_count();
            stmt.query_map([], |r| {
                (0..n)
                    .map(|i| r.get(i))
                    .collect::<rusqlite::Result<Vec<rusqlite::types::Value>>>()
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })();
        match rows {
            Ok(rows) => out.extend(rows.into_iter().map(|r| (table, r))),
            Err(e) => tracing::warn!("the rebuild cannot keep {name}: {e}"),
        }
    }
    out
}

/// Put the kept rows into the new tables. A row that does not fit this
/// build (a newer gic's kind of decision) is left out, and the log says so.
fn put_back(conn: &Connection, rows: Vec<(usize, Vec<rusqlite::types::Value>)>) -> Result<()> {
    for (table, row) in rows {
        let (name, columns) = KEPT[table];
        let marks = vec!["?"; row.len()].join(", ");
        let readable = name != "issue_triage"
            || match row.last() {
                Some(rusqlite::types::Value::Text(writes)) => {
                    serde_json::from_str::<Vec<crate::triage::Write>>(writes).is_ok()
                }
                _ => true,
            };
        let put = readable
            && match conn.execute(
                &format!("INSERT INTO {name} ({columns}) VALUES ({marks})"),
                rusqlite::params_from_iter(row),
            ) {
                Ok(_) => true,
                Err(e)
                    if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) =>
                {
                    false
                }
                Err(e) => return Err(Error::cache(format!("keep {name}"), e)),
            };
        if !put {
            tracing::warn!("the rebuild left out a row of {name} that this gic cannot read");
        }
    }
    Ok(())
}

fn rebuild_in(
    conn: &mut Connection,
    keep: bool,
    seal: impl FnOnce(&Connection) -> Result<()>,
) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin rebuild", e))?;
    let kept = if keep { kept_rows(&tx) } else { Vec::new() };
    // Triggers (one must not fire on a dropped table), views, virtual
    // tables (their own tables go with them), then the rest. Tables of a
    // newer gic go too.
    loop {
        let next: Option<(String, String)> = tx
            .query_row(
                "SELECT type, name FROM sqlite_schema
                 WHERE type IN ('trigger', 'view', 'table') AND substr(name, 1, 7) <> 'sqlite_'
                 ORDER BY type = 'table', type = 'view', sql NOT LIKE 'CREATE VIRTUAL%'
                 LIMIT 1",
                [],
                |r| Ok(Some((r.get(0)?, r.get(1)?))),
            )
            .or_else(none_if_missing)
            .map_err(|e| Error::cache("list the old schema", e))?;
        let Some((kind, name)) = next else { break };
        let kind = match kind.as_str() {
            "trigger" => "TRIGGER",
            "view" => "VIEW",
            _ => "TABLE",
        };
        tx.execute_batch(&format!("DROP {kind} \"{}\"", name.replace('"', "\"\"")))
            .map_err(|e| Error::cache(format!("drop {name}"), e))?;
    }
    apply(&tx, 0)?;
    put_back(&tx, kept)?;
    seal(&tx)?;
    tx.commit().map_err(|e| Error::cache("commit rebuild", e))
}

/// Apply the steps after `applied`, and record this version.
fn apply(tx: &rusqlite::Transaction<'_>, applied: usize) -> Result<()> {
    for (i, step) in STEPS.iter().enumerate().skip(applied) {
        tx.execute_batch(step)
            .map_err(|e| Error::cache(format!("migration step {}", i + 1), e))?;
    }
    tx.pragma_update(None, "user_version", STEPS.len() as i64)
        .map_err(|e| Error::cache("set schema version", e))?;
    tx.execute(
        "INSERT INTO meta (key, value) VALUES ('cache_version', ?1)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [CACHE_VERSION],
    )
    .map_err(|e| Error::cache("write cache version", e))?;
    Ok(())
}

fn check_foreign_keys(conn: &Connection) -> Result<()> {
    let broken: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .map_err(|e| Error::cache("foreign key check", e))?;
    if broken > 0 {
        return Err(Error::Internal(format!(
            "cache has {broken} rows with broken references after migration"
        )));
    }
    Ok(())
}

fn user_version(conn: &Connection) -> Result<usize> {
    let v: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| Error::cache("read schema version", e))?;
    usize::try_from(v).map_err(|_| Error::Internal(format!("negative schema version {v}")))
}

pub(crate) fn none_if_missing<T>(e: rusqlite::Error) -> rusqlite::Result<Option<T>> {
    match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        other => Err(other),
    }
}
