//! Tests for the cache. Each one guards a data-accuracy rule from the spec
//! (`docs/specs/cache-schema.md`), AGENTS.md or NEX-25.

use std::path::PathBuf;
use std::time::Instant;

use ngt_proto::{AccountId, CiState, Host, Mergeable, PrId, PrState, ReviewDecision};
use rusqlite::Connection;

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("ngt-cache-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        Self(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Undoes step 89 (NEX-304): no failed jobs on a run. The other `UNDO_`
/// texts undo it too, as for `UNDO_85`.
const UNDO_89: &str = "ALTER TABLE workflow_runs DROP COLUMN failed_jobs;";

/// Undoes step 88 (#661): no state read alone. Run it first in a test
/// that sets `user_version` to 87. The other `UNDO_` texts undo it too,
/// as for `UNDO_85`.
const UNDO_88: &str = "
ALTER TABLE workflow_runs DROP COLUMN failed_jobs;
DROP INDEX pr_state_due;
ALTER TABLE pull_requests DROP COLUMN state_fetched;
ALTER TABLE pull_requests DROP COLUMN state_next_ms;
ALTER TABLE pull_requests DROP COLUMN state_read_ms;
";

/// Undoes steps 88 and 87 (#661, #645): no state checks of triage rows.
/// Run it first in a test that sets `user_version` to 86. The other
/// `UNDO_` texts undo it too, as for `UNDO_85`.
const UNDO_87: &str = "
ALTER TABLE workflow_runs DROP COLUMN failed_jobs;
DROP INDEX pr_state_due;
ALTER TABLE pull_requests DROP COLUMN state_fetched;
ALTER TABLE pull_requests DROP COLUMN state_next_ms;
ALTER TABLE pull_requests DROP COLUMN state_read_ms;
DROP TABLE issue_state_reads; ALTER TABLE issue_triage_facts DROP COLUMN updated_ms;
";

/// Undoes steps 88, 87 and 86 (#661, #645, #634): no `isRequired` of a
/// check. Run it first in a test that sets `user_version` to 85. The other
/// `UNDO_` texts undo it too, as for `UNDO_85`.
const UNDO_86: &str = "
ALTER TABLE workflow_runs DROP COLUMN failed_jobs;
DROP INDEX pr_state_due;
ALTER TABLE pull_requests DROP COLUMN state_fetched;
ALTER TABLE pull_requests DROP COLUMN state_next_ms;
ALTER TABLE pull_requests DROP COLUMN state_read_ms;
DROP TABLE issue_state_reads; ALTER TABLE issue_triage_facts DROP COLUMN updated_ms;
ALTER TABLE pr_checks DROP COLUMN is_required;
";

/// Undoes steps 86 and 85 (#634, NEX-396): no app of a check. Run it first in a
/// test that sets `user_version` to 84. The other `UNDO_` texts undo it
/// too, except those that only follow another one (`UNDO_69`,
/// `UNDO_57`, `UNDO_75`, `UNDO_74`): SQLite has no `DROP COLUMN IF
/// EXISTS`. Step 84 needs no undo: it runs again (`IF NOT EXISTS`).
const UNDO_85: &str = "
ALTER TABLE workflow_runs DROP COLUMN failed_jobs;
DROP INDEX pr_state_due;
ALTER TABLE pull_requests DROP COLUMN state_fetched;
ALTER TABLE pull_requests DROP COLUMN state_next_ms;
ALTER TABLE pull_requests DROP COLUMN state_read_ms;
DROP TABLE issue_state_reads; ALTER TABLE issue_triage_facts DROP COLUMN updated_ms;
ALTER TABLE pr_checks DROP COLUMN is_required;
ALTER TABLE pr_checks DROP COLUMN app_id; ALTER TABLE check_history DROP COLUMN app_id;
";

/// Undoes steps 85 and 83 (NEX-396, NEX-372): no app of a check, no
/// digest of a PR's words. Run it first in a test that sets
/// `user_version` to 82. The other `UNDO_` texts undo it too.
const UNDO_83: &str = "
ALTER TABLE workflow_runs DROP COLUMN failed_jobs;
DROP INDEX pr_state_due;
ALTER TABLE pull_requests DROP COLUMN state_fetched;
ALTER TABLE pull_requests DROP COLUMN state_next_ms;
ALTER TABLE pull_requests DROP COLUMN state_read_ms;
DROP TABLE issue_state_reads; ALTER TABLE issue_triage_facts DROP COLUMN updated_ms;
ALTER TABLE pr_checks DROP COLUMN is_required;
ALTER TABLE pr_checks DROP COLUMN app_id; ALTER TABLE check_history DROP COLUMN app_id;
ALTER TABLE pr_detail_state DROP COLUMN asks_json;
";

/// Undoes steps 83 and 82 (NEX-372, NEX-427): no digest of a PR's
/// words, no base branch name with a version read, no commits that left
/// a PR at a base change. Run it first in a test that sets
/// `user_version` to 81. The other `UNDO_` texts undo it too.
const UNDO_82: &str = "
ALTER TABLE workflow_runs DROP COLUMN failed_jobs;
DROP INDEX pr_state_due;
ALTER TABLE pull_requests DROP COLUMN state_fetched;
ALTER TABLE pull_requests DROP COLUMN state_next_ms;
ALTER TABLE pull_requests DROP COLUMN state_read_ms;
DROP TABLE issue_state_reads; ALTER TABLE issue_triage_facts DROP COLUMN updated_ms;
ALTER TABLE pr_checks DROP COLUMN is_required;
ALTER TABLE pr_checks DROP COLUMN app_id; ALTER TABLE check_history DROP COLUMN app_id;
ALTER TABLE pr_detail_state DROP COLUMN asks_json;
ALTER TABLE pr_version_reads DROP COLUMN base_ref;
DROP TABLE pr_base_change_left; DROP TABLE pr_base_change_reads;
";

/// Undoes steps 83 to 81 (NEX-372, NEX-427, #613): no digest of a PR's
/// words, no commits that left a PR at a base change, no closing links
/// of landed PRs. Run it first in a test that sets `user_version` to 80.
/// The other `UNDO_` texts undo it too.
const UNDO_81: &str = "
ALTER TABLE workflow_runs DROP COLUMN failed_jobs;
DROP INDEX pr_state_due;
ALTER TABLE pull_requests DROP COLUMN state_fetched;
ALTER TABLE pull_requests DROP COLUMN state_next_ms;
ALTER TABLE pull_requests DROP COLUMN state_read_ms;
DROP TABLE issue_state_reads; ALTER TABLE issue_triage_facts DROP COLUMN updated_ms;
ALTER TABLE pr_checks DROP COLUMN is_required;
ALTER TABLE pr_checks DROP COLUMN app_id; ALTER TABLE check_history DROP COLUMN app_id;
ALTER TABLE pr_detail_state DROP COLUMN asks_json;
ALTER TABLE pr_version_reads DROP COLUMN base_ref;
DROP TABLE IF EXISTS pr_base_change_left; DROP TABLE IF EXISTS pr_base_change_reads;
DROP TABLE landed_pr_closes; DROP TABLE landed_pr_closes_failed;
";

/// Undoes steps 82 to 80 (NEX-427, #613, NEX-426): no commits that left
/// at a base change, no closing links of landed PRs, no issue fields,
/// and no update time with an issue's detail. Run it first in a test
/// that sets `user_version` to 79. The other `UNDO_` texts undo it too.
const UNDO_80: &str = "
ALTER TABLE workflow_runs DROP COLUMN failed_jobs;
DROP INDEX pr_state_due;
ALTER TABLE pull_requests DROP COLUMN state_fetched;
ALTER TABLE pull_requests DROP COLUMN state_next_ms;
ALTER TABLE pull_requests DROP COLUMN state_read_ms;
DROP TABLE issue_state_reads; ALTER TABLE issue_triage_facts DROP COLUMN updated_ms;
ALTER TABLE pr_checks DROP COLUMN is_required;
ALTER TABLE pr_checks DROP COLUMN app_id; ALTER TABLE check_history DROP COLUMN app_id;
ALTER TABLE pr_detail_state DROP COLUMN asks_json;
ALTER TABLE pr_version_reads DROP COLUMN base_ref;
DROP TABLE IF EXISTS pr_base_change_left; DROP TABLE IF EXISTS pr_base_change_reads;
DROP TABLE IF EXISTS landed_pr_closes; DROP TABLE IF EXISTS landed_pr_closes_failed;
ALTER TABLE issues DROP COLUMN fields_json; ALTER TABLE issue_details DROP COLUMN updated_ms;
";

/// Undoes steps 80 and 79 (NEX-426, NEX-423): no issue fields, links or
/// fix titles. Run it first in a test that sets `user_version` to 78.
/// The other `UNDO_` texts undo it too.
const UNDO_79: &str = "
ALTER TABLE workflow_runs DROP COLUMN failed_jobs;
DROP INDEX pr_state_due;
ALTER TABLE pull_requests DROP COLUMN state_fetched;
ALTER TABLE pull_requests DROP COLUMN state_next_ms;
ALTER TABLE pull_requests DROP COLUMN state_read_ms;
DROP TABLE issue_state_reads; ALTER TABLE issue_triage_facts DROP COLUMN updated_ms;
ALTER TABLE pr_checks DROP COLUMN is_required;
ALTER TABLE pr_checks DROP COLUMN app_id; ALTER TABLE check_history DROP COLUMN app_id;
ALTER TABLE pr_detail_state DROP COLUMN asks_json;
ALTER TABLE pr_version_reads DROP COLUMN base_ref;
DROP TABLE IF EXISTS pr_base_change_left; DROP TABLE IF EXISTS pr_base_change_reads;
DROP TABLE IF EXISTS landed_pr_closes; DROP TABLE IF EXISTS landed_pr_closes_failed;
ALTER TABLE issues DROP COLUMN fields_json; ALTER TABLE issue_details DROP COLUMN updated_ms;
DROP TABLE issue_related; ALTER TABLE issue_fixes DROP COLUMN title;
";

/// Undoes steps 79 and 78 (NEX-423, NEX-424): no issue links or fix
/// titles, no triage repos, facts or asks. Run it first in a test that
/// sets `user_version` to 77. The other `UNDO_` texts drop these tables
/// too.
const UNDO_78: &str = "
ALTER TABLE workflow_runs DROP COLUMN failed_jobs;
DROP INDEX pr_state_due;
ALTER TABLE pull_requests DROP COLUMN state_fetched;
ALTER TABLE pull_requests DROP COLUMN state_next_ms;
ALTER TABLE pull_requests DROP COLUMN state_read_ms;
DROP TABLE issue_state_reads; ALTER TABLE issue_triage_facts DROP COLUMN updated_ms;
ALTER TABLE pr_checks DROP COLUMN is_required;
ALTER TABLE pr_checks DROP COLUMN app_id; ALTER TABLE check_history DROP COLUMN app_id;
ALTER TABLE pr_detail_state DROP COLUMN asks_json;
ALTER TABLE pr_version_reads DROP COLUMN base_ref;
DROP TABLE IF EXISTS pr_base_change_left; DROP TABLE IF EXISTS pr_base_change_reads;
DROP TABLE IF EXISTS landed_pr_closes; DROP TABLE IF EXISTS landed_pr_closes_failed;
ALTER TABLE issues DROP COLUMN fields_json; ALTER TABLE issue_details DROP COLUMN updated_ms;
DROP TABLE issue_related; ALTER TABLE issue_fixes DROP COLUMN title;
DROP TABLE issue_triage_asked; DROP TABLE issue_triage_facts; DROP TABLE triage_repos;
";

/// Undoes step 77 (NEX-406): no check attempt or description (and the
/// tables and columns of steps 78 and 79). Run it
/// first in a test that sets `user_version` below 77 and does not run
/// `UNDO_76`, `UNDO_70` or `UNDO_58` (they hold it).
const UNDO_77: &str = "
ALTER TABLE workflow_runs DROP COLUMN failed_jobs;
DROP INDEX pr_state_due;
ALTER TABLE pull_requests DROP COLUMN state_fetched;
ALTER TABLE pull_requests DROP COLUMN state_next_ms;
ALTER TABLE pull_requests DROP COLUMN state_read_ms;
DROP TABLE issue_state_reads; ALTER TABLE issue_triage_facts DROP COLUMN updated_ms;
ALTER TABLE pr_checks DROP COLUMN is_required;
ALTER TABLE pr_checks DROP COLUMN app_id; ALTER TABLE check_history DROP COLUMN app_id;
ALTER TABLE pr_detail_state DROP COLUMN asks_json;
ALTER TABLE pr_version_reads DROP COLUMN base_ref;
DROP TABLE IF EXISTS pr_base_change_left; DROP TABLE IF EXISTS pr_base_change_reads;
DROP TABLE IF EXISTS landed_pr_closes; DROP TABLE IF EXISTS landed_pr_closes_failed;
ALTER TABLE issues DROP COLUMN fields_json; ALTER TABLE issue_details DROP COLUMN updated_ms;
DROP TABLE IF EXISTS issue_related; ALTER TABLE issue_fixes DROP COLUMN title;
DROP TABLE IF EXISTS issue_triage_asked; DROP TABLE IF EXISTS issue_triage_facts;
DROP TABLE IF EXISTS triage_repos;
ALTER TABLE pr_checks DROP COLUMN description;
ALTER TABLE pr_checks DROP COLUMN attempt;
";

/// Undoes steps 77 and 76: no check attempt or description (step 77,
/// NEX-406), no branch names of base changes (step 76, NEX-401,
/// NEX-428). Run it first in a test that sets `user_version` below 76
/// and does not run `UNDO_70` or `UNDO_58` (they hold it), before
/// `UNDO_75`.
const UNDO_76: &str = "
ALTER TABLE workflow_runs DROP COLUMN failed_jobs;
DROP INDEX pr_state_due;
ALTER TABLE pull_requests DROP COLUMN state_fetched;
ALTER TABLE pull_requests DROP COLUMN state_next_ms;
ALTER TABLE pull_requests DROP COLUMN state_read_ms;
DROP TABLE issue_state_reads; ALTER TABLE issue_triage_facts DROP COLUMN updated_ms;
ALTER TABLE pr_checks DROP COLUMN is_required;
ALTER TABLE pr_checks DROP COLUMN app_id; ALTER TABLE check_history DROP COLUMN app_id;
ALTER TABLE pr_detail_state DROP COLUMN asks_json;
ALTER TABLE pr_version_reads DROP COLUMN base_ref;
DROP TABLE IF EXISTS pr_base_change_left; DROP TABLE IF EXISTS pr_base_change_reads;
DROP TABLE IF EXISTS landed_pr_closes; DROP TABLE IF EXISTS landed_pr_closes_failed;
ALTER TABLE issues DROP COLUMN fields_json; ALTER TABLE issue_details DROP COLUMN updated_ms;
DROP TABLE IF EXISTS issue_related; ALTER TABLE issue_fixes DROP COLUMN title;
DROP TABLE IF EXISTS issue_triage_asked; DROP TABLE IF EXISTS issue_triage_facts;
DROP TABLE IF EXISTS triage_repos;
ALTER TABLE pr_checks DROP COLUMN description;
ALTER TABLE pr_checks DROP COLUMN attempt;
ALTER TABLE pr_timeline_events DROP COLUMN automatic;
ALTER TABLE pr_timeline_events DROP COLUMN to_ref;
ALTER TABLE pr_timeline_events DROP COLUMN from_ref;
";

/// Undoes step 75 (NEX-318): no time a review comment was sent. Run it
/// first in a test that sets `user_version` below 75 and does not run
/// `UNDO_70` or `UNDO_58` (they hold it).
const UNDO_75: &str = "
DROP TABLE IF EXISTS pr_base_change_left; DROP TABLE IF EXISTS pr_base_change_reads;
DROP TABLE IF EXISTS landed_pr_closes; DROP TABLE IF EXISTS landed_pr_closes_failed;
ALTER TABLE review_comments DROP COLUMN published_at_ms;
";

/// Undoes step 74 (NEX-421): no issues. Run it first in a test that
/// sets `user_version` below 74, after `UNDO_75`.
const UNDO_74: &str = "
DROP TABLE IF EXISTS pr_base_change_left; DROP TABLE IF EXISTS pr_base_change_reads;
DROP TABLE IF EXISTS landed_pr_closes; DROP TABLE IF EXISTS landed_pr_closes_failed;
DROP TABLE issue_triage; DROP TABLE issue_members;
DROP TABLE issue_comment_fts; DROP TABLE issue_comment_trigram; DROP TABLE issue_comments;
DROP TABLE issue_details;
DROP TABLE issue_fts; DROP TABLE issue_trigram; DROP VIEW issue_text;
DROP TABLE issue_bodies; DROP TABLE issue_fixes; DROP TABLE issues;
";

/// Undoes steps 77 to 70: no check attempt or description (step 77,
/// NEX-406), no branch names of base changes (step 76, NEX-401,
/// NEX-428), no time a review comment was sent (step 75, NEX-318), no
/// issues (step 74, NEX-421), no base drift (steps 73 and
/// 72, NEX-410, NEX-387), no journey rule on the life line (step 71,
/// NEX-384), no base commit with a detail (step 70, NEX-382). Run it
/// first in a test that sets `user_version` below 70.
const UNDO_70: &str = "
ALTER TABLE workflow_runs DROP COLUMN failed_jobs;
DROP INDEX pr_state_due;
ALTER TABLE pull_requests DROP COLUMN state_fetched;
ALTER TABLE pull_requests DROP COLUMN state_next_ms;
ALTER TABLE pull_requests DROP COLUMN state_read_ms;
DROP TABLE issue_state_reads; ALTER TABLE issue_triage_facts DROP COLUMN updated_ms;
ALTER TABLE pr_checks DROP COLUMN is_required;
ALTER TABLE pr_checks DROP COLUMN app_id; ALTER TABLE check_history DROP COLUMN app_id;
ALTER TABLE pr_detail_state DROP COLUMN asks_json;
ALTER TABLE pr_version_reads DROP COLUMN base_ref;
DROP TABLE IF EXISTS pr_base_change_left; DROP TABLE IF EXISTS pr_base_change_reads;
DROP TABLE IF EXISTS landed_pr_closes; DROP TABLE IF EXISTS landed_pr_closes_failed;
DROP TABLE IF EXISTS issue_related; ALTER TABLE issue_fixes DROP COLUMN title;
DROP TABLE IF EXISTS issue_triage_asked; DROP TABLE IF EXISTS issue_triage_facts;
DROP TABLE IF EXISTS triage_repos;
ALTER TABLE pr_checks DROP COLUMN description;
ALTER TABLE pr_checks DROP COLUMN attempt;
ALTER TABLE pr_timeline_events DROP COLUMN automatic;
ALTER TABLE pr_timeline_events DROP COLUMN to_ref;
ALTER TABLE pr_timeline_events DROP COLUMN from_ref;
ALTER TABLE review_comments DROP COLUMN published_at_ms;
DROP TABLE IF EXISTS issue_triage; DROP TABLE IF EXISTS issue_members;
DROP TABLE IF EXISTS issue_comment_fts; DROP TABLE IF EXISTS issue_comment_trigram;
DROP TABLE IF EXISTS issue_comments; DROP TABLE IF EXISTS issue_details;
DROP TABLE IF EXISTS issue_fts; DROP TABLE IF EXISTS issue_trigram;
DROP VIEW IF EXISTS issue_text; DROP TABLE IF EXISTS issue_bodies;
DROP TABLE IF EXISTS issue_fixes; DROP TABLE IF EXISTS issues;
DROP TABLE pr_base_drift;
ALTER TABLE pr_detail_state DROP CONSTRAINT life_journey;
ALTER TABLE pr_detail_state DROP COLUMN base_oid;
";

/// Undoes step 69 (NEX-380): no mapping numbers on landed commits. Run
/// it first in a test that sets `user_version` below 69, after `UNDO_70`.
const UNDO_69: &str = "
DROP TABLE IF EXISTS pr_base_change_left; DROP TABLE IF EXISTS pr_base_change_reads;
DROP TABLE IF EXISTS landed_pr_closes; DROP TABLE IF EXISTS landed_pr_closes_failed;
DROP TRIGGER landed_mapped_seq_stays; DROP TRIGGER landed_mapped_seq_required;
DROP INDEX landed_mapped_seq; ALTER TABLE landed_commits DROP COLUMN mapped_seq;
DELETE FROM meta WHERE key = 'landed_seq';
";

/// Undoes steps 77 to 58, as a cache from an older release holds them:
/// no check attempt or description (step 77, NEX-406),
/// no branch names of base changes (step 76, NEX-401, NEX-428),
/// no time a review comment was sent (step 75, NEX-318),
/// no issues (step 74, NEX-421),
/// no base drift (steps 73 and 72, NEX-410, NEX-387),
/// no journey rule on the life line (step 71, NEX-384),
/// no base commit with a detail (step 70, NEX-382),
/// no mapping numbers on landed commits (step 69, NEX-380),
/// no actor kind on events (step 68; step 67 changes data only),
/// no failed push workflows or missing rollups (step 66), no rollup on
/// landed commits (step 65), no earlier attempt read (step
/// 64; step 63 changes data only), no
/// config repos not found (step 62), no CI state with a detail (step
/// 61), no index on head branches (step 60; step 59 changes data only),
/// the body in the PR row (here last), and the search indexes read it
/// there.
const UNDO_58: &str = "
ALTER TABLE workflow_runs DROP COLUMN failed_jobs;
DROP INDEX pr_state_due;
ALTER TABLE pull_requests DROP COLUMN state_fetched;
ALTER TABLE pull_requests DROP COLUMN state_next_ms;
ALTER TABLE pull_requests DROP COLUMN state_read_ms;
DROP TABLE issue_state_reads; ALTER TABLE issue_triage_facts DROP COLUMN updated_ms;
ALTER TABLE pr_checks DROP COLUMN is_required;
ALTER TABLE pr_checks DROP COLUMN app_id; ALTER TABLE check_history DROP COLUMN app_id;
ALTER TABLE pr_detail_state DROP COLUMN asks_json;
ALTER TABLE pr_version_reads DROP COLUMN base_ref;
DROP TABLE IF EXISTS pr_base_change_left; DROP TABLE IF EXISTS pr_base_change_reads;
DROP TABLE IF EXISTS landed_pr_closes; DROP TABLE IF EXISTS landed_pr_closes_failed;
DROP TABLE IF EXISTS issue_related; ALTER TABLE issue_fixes DROP COLUMN title;
DROP TABLE IF EXISTS issue_triage_asked; DROP TABLE IF EXISTS issue_triage_facts;
DROP TABLE IF EXISTS triage_repos;
ALTER TABLE pr_checks DROP COLUMN description;
ALTER TABLE pr_checks DROP COLUMN attempt;
ALTER TABLE pr_timeline_events DROP COLUMN automatic;
ALTER TABLE pr_timeline_events DROP COLUMN to_ref;
ALTER TABLE pr_timeline_events DROP COLUMN from_ref;
ALTER TABLE review_comments DROP COLUMN published_at_ms;
DROP TABLE IF EXISTS issue_triage; DROP TABLE IF EXISTS issue_members;
DROP TABLE IF EXISTS issue_comment_fts; DROP TABLE IF EXISTS issue_comment_trigram;
DROP TABLE IF EXISTS issue_comments; DROP TABLE IF EXISTS issue_details;
DROP TABLE IF EXISTS issue_fts; DROP TABLE IF EXISTS issue_trigram;
DROP VIEW IF EXISTS issue_text; DROP TABLE IF EXISTS issue_bodies;
DROP TABLE IF EXISTS issue_fixes; DROP TABLE IF EXISTS issues;
DROP TABLE pr_base_drift;
ALTER TABLE pr_detail_state DROP CONSTRAINT life_journey;
ALTER TABLE pr_detail_state DROP COLUMN base_oid;
DROP TRIGGER landed_mapped_seq_stays; DROP TRIGGER landed_mapped_seq_required;
DROP INDEX landed_mapped_seq; ALTER TABLE landed_commits DROP COLUMN mapped_seq;
DELETE FROM meta WHERE key = 'landed_seq';
ALTER TABLE events DROP COLUMN actor_kind;
ALTER TABLE landed_commits DROP COLUMN rollup_missing_ms;
ALTER TABLE landed_commits DROP COLUMN rollup_failed_push;
ALTER TABLE landed_commits DROP COLUMN rollup_failed;
ALTER TABLE landed_commits DROP COLUMN rollup_state;
ALTER TABLE landed_commits DROP COLUMN rollup_read_ms;
ALTER TABLE workflow_runs DROP COLUMN jobs;
ALTER TABLE workflow_runs DROP COLUMN earlier_read;
DROP TABLE config_repos_not_found;
ALTER TABLE pr_detail_state DROP COLUMN ci_state;
DROP INDEX pr_head_ref;
DROP TRIGGER pr_ai; DROP TRIGGER pr_bd; DROP TRIGGER pr_au;
DROP TRIGGER pr_body_ai; DROP TRIGGER pr_body_au; DROP TRIGGER pr_body_ad;
DROP TRIGGER pr_body_stays;
DROP TABLE pr_fts; DROP TABLE pr_trigram; DROP VIEW pr_text;
ALTER TABLE pull_requests ADD COLUMN body TEXT NOT NULL DEFAULT '';
UPDATE pull_requests SET body = (SELECT b.body FROM pr_bodies b WHERE b.pr_pk = pk)
  WHERE pk IN (SELECT pr_pk FROM pr_bodies);
DROP TABLE pr_bodies;
CREATE VIRTUAL TABLE pr_fts USING fts5 (
  title, body,
  content = 'pull_requests', content_rowid = 'pk',
  tokenize = \"unicode61 remove_diacritics 2\",
  prefix = '2 3'
);
CREATE VIRTUAL TABLE pr_trigram USING fts5 (
  title, body,
  content = 'pull_requests', content_rowid = 'pk',
  tokenize = \"trigram remove_diacritics 1\"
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
PRAGMA user_version = 57;
";

/// Undoes steps 57 to 45, as a cache from an older release holds them.
/// Run `UNDO_58` first.
/// Step 57 (founder report 2026-11-06): no PR reads of pushes. Step 56
/// (founder report 2026-11-05): no landed PR sizes. Step 55
/// (NEX-258): no commit patches. Step 54 (NEX-261): no issue
/// links. Step 53 (NEX-261): no changes since
/// my review. Step 52 (NEX-263): no life line. Step 51 (NEX-261): no review request
/// times. Step 50 (NEX-263): no
/// check history. Step 49 (NEX-262): no kind for a
/// landed PR's author. Step 48 (NEX-234): merged PRs with their files, and path facts. Step
/// 47 (NEX-247): no counts of the PR's own change. Step 46 (NEX-244):
/// commit files with counts always (0 for none), and compared files
/// without `not_utf8`. Step 45 (NEX-237): `author_is_bot` flags and
/// `bot` in stored reviews and comments.
const UNDO_57: &str = "
DROP TABLE IF EXISTS landed_pr_closes; DROP TABLE IF EXISTS landed_pr_closes_failed;
DROP TABLE IF EXISTS issue_triage_asked; DROP TABLE IF EXISTS issue_triage_facts;
DROP TABLE IF EXISTS triage_repos;
DROP TABLE event_pr_reads;
ALTER TABLE landed_commits DROP COLUMN pr_changed_files;
ALTER TABLE landed_commits DROP COLUMN pr_deletions;
ALTER TABLE landed_commits DROP COLUMN pr_additions;
ALTER TABLE landed_commits DROP COLUMN pr_size_at_ms;
DROP TRIGGER commit_files_patch_insert;
ALTER TABLE commit_files DROP COLUMN patch;
ALTER TABLE commit_file_lists DROP COLUMN patches;
ALTER TABLE sync_state DROP COLUMN links_error;
DROP TABLE issue_links;
ALTER TABLE sync_state DROP COLUMN since_error;
DROP TABLE review_since;
ALTER TABLE pr_detail_state DROP COLUMN life_json;
ALTER TABLE sync_state DROP COLUMN asks_error;
ALTER TABLE pull_requests DROP COLUMN asked_at_ms;
ALTER TABLE pull_requests DROP COLUMN asked_read_ms;
ALTER TABLE pull_requests DROP COLUMN asked_updated_ms;
DROP TABLE check_history;
ALTER TABLE landed_commits DROP COLUMN pr_author_kind;
DROP TABLE path_kinds; DROP TABLE path_facts; DROP TABLE merged_pr_files;
DROP TABLE merged_prs; DROP TABLE merged_windows;
DROP TRIGGER version_compare_files_fit_insert;
DROP TRIGGER version_compare_files_fit_update;
ALTER TABLE version_compares DROP COLUMN own_complete;
ALTER TABLE version_compare_files DROP COLUMN was_deletions;
ALTER TABLE version_compare_files DROP COLUMN was_additions;
ALTER TABLE version_compare_files DROP COLUMN own_deletions;
ALTER TABLE version_compare_files DROP COLUMN own_additions;
CREATE TABLE commit_files_old (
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
INSERT INTO commit_files_old
  SELECT repo_db_id, oid, position, path, previous_path, status,
         coalesce(additions, 0), coalesce(deletions, 0)
  FROM commit_files;
DROP TABLE commit_files;
ALTER TABLE commit_files_old RENAME TO commit_files;
CREATE TABLE version_compare_files_old (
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
INSERT INTO version_compare_files_old SELECT * FROM version_compare_files;
DROP TABLE version_compare_files;
ALTER TABLE version_compare_files_old RENAME TO version_compare_files;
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
ALTER TABLE pull_requests DROP COLUMN bot_changes_requested;
ALTER TABLE pull_requests DROP COLUMN bot_approvals;
ALTER TABLE pull_requests ADD COLUMN author_is_bot INTEGER NOT NULL DEFAULT 0
  CHECK (author_is_bot IN (0, 1));
UPDATE pull_requests SET author_is_bot = (author_kind IS 'bot');
ALTER TABLE pull_requests DROP COLUMN author_kind;
ALTER TABLE review_comments ADD COLUMN author_is_bot INTEGER NOT NULL DEFAULT 0
  CHECK (author_is_bot IN (0, 1));
UPDATE review_comments SET author_is_bot = (author_kind IS 'bot');
ALTER TABLE review_comments DROP COLUMN author_kind;
UPDATE pr_detail_state SET
  reviews_json = (SELECT json_group_array(json(json_set(json_remove(j.value, '$.kind'), '$.bot',
      json(CASE WHEN j.value ->> 'kind' = 'bot' THEN 'true' ELSE 'false' END))) ORDER BY j.key)
    FROM json_each(reviews_json) j),
  opinions_json = CASE WHEN opinions_json IS NOT NULL THEN json_set(opinions_json, '$.reviews',
    json((SELECT json_group_array(json(json_set(json_remove(j.value, '$.kind'), '$.bot',
      json(CASE WHEN j.value ->> 'kind' = 'bot' THEN 'true' ELSE 'false' END))) ORDER BY j.key)
    FROM json_each(opinions_json, '$.reviews') j))) END,
  conversation_json = CASE WHEN conversation_json IS NOT NULL THEN json_set(conversation_json, '$.comments',
    json((SELECT json_group_array(json(json_set(json_remove(j.value, '$.kind'), '$.bot',
      json(CASE WHEN j.value ->> 'kind' = 'bot' THEN 'true' ELSE 'false' END))) ORDER BY j.key)
    FROM json_each(conversation_json, '$.comments') j))) END;
PRAGMA user_version = 44;
";

fn owner(user: u64, scopes: &str) -> Owner {
    Owner {
        account: AccountId {
            host: Host::github_com(),
            user_db_id: user,
        },
        login: format!("user{user}"),
        scopes: scopes.into(),
    }
}

fn pr(repo: u64, number: u64, title: &str, updated: i64) -> PrRecord {
    PrRecord {
        repo: RepoRecord {
            db_id: repo,
            node_id: format!("R_{repo}"),
            full_name: format!("org/repo{repo}"),
            is_private: false,
        },
        number,
        node_id: format!("PR_{repo}_{number}"),
        title: title.into(),
        body: format!("body of {title}"),
        author_login: Some("octocat".into()),
        author_kind: ngt_proto::AuthorKind::User,
        state: PrState::Open,
        is_draft: false,
        labels: vec![Label {
            name: "bug".into(),
            color: "d73a4a".into(),
        }],
        comments_count: 2,
        created_at_ms: 1_000,
        updated_at_ms: updated,
        host_updated_at: "2026-09-24T10:00:00Z".into(),
        details: None,
    }
}

fn with_ci(mut p: PrRecord, ci: Option<CiState>, review: Option<ReviewDecision>) -> PrRecord {
    p.details = Some(PrDetails {
        stack: None,
        read_by_viewer: None,
        base_ref: None,
        head_ref: None,
        my_review: None,
        review_decision: review,
        ci_state: ci,
        head_sha: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
        ci_known: true,
        head_at_ms: None,
        review_known: true,
        opinions: None,
        size: None,
        mergeable: None,
    });
    p
}

fn fetch(key: &str, started: i64, complete: bool, prs: Vec<PrRecord>) -> SectionFetch {
    SectionFetch {
        section_key: key.into(),
        started_ms: started,
        finished_ms: started,
        complete,
        total: prs.len() as u64,
        prs,
        hidden: None,
        read_all: complete,
    }
}

/// NEX-169: a page of a first sync shows its rows at once, without a
/// sync time. Once a sync is stored, a page of an older walk adds nothing:
/// that sync pruned what left. A page of a newer walk (NEX-220) adds its
/// rows and leaves the sync as stored.
#[tokio::test]
async fn a_page_shows_rows_unless_a_newer_sync_is_stored() {
    let dir = Dir::new("section-page");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let stored = cache
        .record_section_page("s".into(), 1_000, vec![pr(1, 1, "a", 1_000)])
        .await
        .unwrap();
    assert!(stored);
    let view = cache.section("s".into(), 100).await.unwrap();
    assert_eq!(view.prs.len(), 1);
    assert!(view.sync.is_none_or(|s| s.last_synced_at_ms.is_none()));

    cache
        .record_section_fetch(fetch("s", 2_000, true, vec![pr(1, 2, "b", 2_000)]))
        .await
        .unwrap();
    let stored = cache
        .record_section_page("s".into(), 1_000, vec![pr(1, 3, "c", 1_000)])
        .await
        .unwrap();
    assert!(!stored, "the stored sync stands");
    let view = cache.section("s".into(), 100).await.unwrap();
    assert_eq!(
        view.prs.iter().map(|p| p.id.number).collect::<Vec<_>>(),
        [2]
    );

    let synced = view.sync.clone();
    let stored = cache
        .record_section_page("s".into(), 3_000, vec![pr(1, 4, "d", 3_000)])
        .await
        .unwrap();
    assert!(stored, "a newer walk shows its page");
    let view = cache.section("s".into(), 100).await.unwrap();
    assert_eq!(
        view.prs.iter().map(|p| p.id.number).collect::<Vec<_>>(),
        [4, 2],
        "the page prunes nothing"
    );
    assert_eq!(view.sync, synced, "a page does not sync");
}

/// NEX-169 review: a first walk that stopped after a page (a failure, or
/// a quit) leaves rows whose waiting workflows were never read. Their
/// green rollup reads "not checked", never passing, in the list and `:next`
/// (the CI board reads rows the same way), until a check answers (#658).
#[tokio::test]
async fn rows_of_a_walk_that_never_ended_are_not_passing() {
    use crate::ci::{CiNow, Why};
    use crate::next::Source;
    let dir = Dir::new("section-page-stopped");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let key = Source::Mine.section().key;
    let green = with_ci(pr(1, 1, "a", 1_000), Some(CiState::Success), None);
    cache
        .record_section_page(key.clone(), 1_000, vec![green.clone()])
        .await
        .unwrap();
    let failed = Error::Internal("page 2 failed".into());
    cache
        .record_section_failure(key.clone(), 1_000, &failed, None)
        .await
        .unwrap();
    let ci = |p: &PrSummary| p.details.as_ref().unwrap().ci(2_000);
    let unchecked = CiNow::Unknown(Why::NotChecked);
    let view = cache.section(key.clone(), 100).await.unwrap();
    assert_eq!(ci(&view.prs[0]), unchecked, "the list");
    let next = cache.next_inputs(100).await.unwrap();
    assert_eq!(ci(&next.mine[0]), unchecked, ":next");

    cache
        .record_section_fetch(fetch(&key, 3_000, true, vec![green.clone()]))
        .await
        .unwrap();
    let view = cache.section(key.clone(), 100).await.unwrap();
    assert_eq!(
        ci(&view.prs[0]),
        unchecked,
        "#658: the sync alone is no check"
    );

    // NEX-220: a later walk's page with a new head whose waiting
    // workflows are not read reads "not checked" too, until its check.
    let read = crate::provider::Waiting {
        node_id: green.node_id.clone(),
        head_sha: green.details.as_ref().unwrap().head_sha.clone().unwrap(),
        ci_state: Some(CiState::Success),
        ci_known: true,
        waiting: Some(0),
    };
    cache
        .record_waiting(3_000, vec![read.clone()])
        .await
        .unwrap();
    let view = cache.section(key.clone(), 100).await.unwrap();
    assert_eq!(ci(&view.prs[0]), CiNow::Known(Some(CiState::Success)));
    let mut pushed = green.clone();
    pushed.updated_at_ms = 4_000;
    pushed.details.as_mut().unwrap().head_sha = Some("b".repeat(40));
    cache
        .record_section_page(key.clone(), 4_000, vec![pushed.clone()])
        .await
        .unwrap();
    let view = cache.section(key.clone(), 100).await.unwrap();
    assert_eq!(ci(&view.prs[0]), unchecked, "the list, a later walk");
    let next = cache.next_inputs(100).await.unwrap();
    assert_eq!(ci(&next.mine[0]), unchecked, ":next, a later walk");
    cache
        .record_section_fetch(fetch(&key, 4_000, true, vec![pushed]))
        .await
        .unwrap();
    let pushed_read = crate::provider::Waiting {
        head_sha: "b".repeat(40),
        ..read
    };
    cache
        .record_waiting(4_100, vec![pushed_read])
        .await
        .unwrap();
    let view = cache.section(key, 100).await.unwrap();
    assert_eq!(ci(&view.prs[0]), CiNow::Known(Some(CiState::Success)));
}

/// NEX-107: a section read is one snapshot, even while another process
/// writes: the status and every row come from the same sync. Two handles
/// are two connections, as two processes are.
#[tokio::test]
async fn a_section_read_is_one_snapshot_while_another_process_writes() {
    let dir = Dir::new("section-snapshot");
    let writer = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let reader = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let snapshot = |t: i64| fetch("s", t, true, (1..=20).map(|n| pr(1, n, "a", t)).collect());
    writer.record_section_fetch(snapshot(1_000)).await.unwrap();
    let writes = async {
        for t in 1_001..1_400 {
            writer.record_section_fetch(snapshot(t)).await.unwrap();
        }
    };
    let reads = async {
        let mut mixed = 0;
        for _ in 0..400 {
            let v = reader.section("s".into(), 50).await.unwrap();
            let synced = v.sync.unwrap().last_synced_at_ms;
            if v.prs.iter().any(|p| Some(p.fetched_at_ms) != synced) {
                mixed += 1;
            }
        }
        mixed
    };
    let ((), mixed) = tokio::join!(writes, reads);
    assert_eq!(mixed, 0, "reads that mixed two syncs");
}

/// NEX-63: PRs an organization kept from the token are stored with the
/// fetch that missed them: kept, and kept from pruning; a failure leaves
/// the last good fetch's note; the next good fetch replaces it.
#[tokio::test]
async fn hidden_prs_are_said_until_a_fetch_sees_them() {
    use crate::provider::Hidden;
    let dir = Dir::new("hidden-prs");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let hidden = Hidden {
        count: 2,
        why: "an organization on github.com requires SAML single sign-on for this token".into(),
        hint: "Authorize the token in the browser: https://github.com/orgs/acme/sso".into(),
    };
    cache
        .record_section_fetch(fetch(
            "s",
            100,
            true,
            vec![pr(1, 1, "a", 10), pr(1, 2, "b", 10)],
        ))
        .await
        .unwrap();
    let mut partial = fetch("s", 200, false, vec![pr(1, 1, "a", 20)]);
    partial.hidden = Some(hidden.clone());
    cache.record_section_fetch(partial).await.unwrap();
    let view = cache.section("s".into(), 10).await.unwrap();
    assert_eq!(view.prs.len(), 2, "an incomplete fetch removes nothing");
    assert_eq!(view.sync.as_ref().unwrap().hidden.as_ref(), Some(&hidden));
    let err = crate::Error::RateLimited {
        host: "github.com".into(),
        retry_after_secs: 60,
    };
    cache
        .record_section_failure("s".into(), 300, &err, None)
        .await
        .unwrap();
    let sync = cache.section("s".into(), 10).await.unwrap().sync.unwrap();
    assert_eq!(sync.hidden.as_ref(), Some(&hidden));
    cache
        .record_section_fetch(fetch("s", 400, true, vec![pr(1, 1, "a", 30)]))
        .await
        .unwrap();
    let sync = cache.section("s".into(), 10).await.unwrap().sync.unwrap();
    assert_eq!(sync.hidden, None);
    // The doctor sees it too, read-only.
    let mut partial = fetch("s", 500, false, vec![]);
    partial.hidden = Some(hidden.clone());
    cache.record_section_fetch(partial).await.unwrap();
    let info = inspect::inspect(cache.path(), false, crate::time::now_ms()).unwrap();
    assert_eq!(info.sections[0].hidden.as_ref(), Some(&hidden));
}

fn id(repo: u64, number: u64) -> PrId {
    PrId {
        host: Host::github_com(),
        repo_db_id: repo,
        number,
    }
}

async fn keys(cache: &Cache, section: &str) -> Vec<(u64, u64)> {
    cache
        .section(section.into(), 100)
        .await
        .unwrap()
        .prs
        .into_iter()
        .map(|s| (s.id.repo_db_id, s.id.number))
        .collect()
}

async fn summary(cache: &Cache, repo: u64, number: u64) -> PrSummary {
    cache
        .get_pr(id(repo, number))
        .await
        .unwrap()
        .unwrap()
        .summary
}

#[tokio::test]
async fn stores_and_reads_back_exactly() {
    let dir = Dir::new("roundtrip");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let record = with_ci(
        pr(10, 7, "Fix flaky test", 5_000),
        Some(CiState::Failure),
        Some(ReviewDecision::ChangesRequested),
    );
    cache
        .record_section_fetch(fetch("s", 100, true, vec![record.clone()]))
        .await
        .unwrap();

    let view = cache.get_pr(id(10, 7)).await.unwrap().unwrap();
    let s = &view.summary;
    assert_eq!(s.id.to_string(), "pr:gh:10:7");
    assert_eq!(s.pr_ref.to_string(), "org/repo10#7");
    assert_eq!(s.title, record.title);
    assert_eq!(view.body, record.body);
    assert_eq!(s.author_login, record.author_login);
    assert_eq!(s.state, PrState::Open);
    assert_eq!(s.labels, record.labels);
    assert_eq!(s.comments_count, 2);
    // Every time is the fetch's start, not the write time.
    assert_eq!(
        (s.created_at_ms, s.updated_at_ms, s.fetched_at_ms),
        (1_000, 5_000, 100)
    );
    let d = s.details.as_ref().unwrap();
    assert_eq!(d.review_decision, Some(ReviewDecision::ChangesRequested));
    assert_eq!(d.ci_state, Some(CiState::Failure));
    assert_eq!(d.fetched_at_ms, 100);
}

#[tokio::test]
async fn unknown_details_stay_unknown_and_old_details_keep_their_age() {
    let dir = Dir::new("details");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();

    // Never fetched: no details, not "none".
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    assert_eq!(summary(&cache, 1, 1).await.details, None);

    // Fetched: a dated answer.
    let a = with_ci(
        pr(1, 1, "a", 10),
        Some(CiState::Success),
        Some(ReviewDecision::Approved),
    );
    cache
        .record_section_fetch(fetch("s", 200, true, vec![a]))
        .await
        .unwrap();

    // A later response without details keeps the old answer and its old time.
    cache
        .record_section_fetch(fetch("s", 300, true, vec![pr(1, 1, "a", 20)]))
        .await
        .unwrap();
    let s = summary(&cache, 1, 1).await;
    assert_eq!(s.fetched_at_ms, 300);
    let d = s.details.unwrap();
    assert_eq!(d.review_decision, Some(ReviewDecision::Approved));
    assert_eq!(d.ci_state, Some(CiState::Success));
    assert_eq!(
        d.head_sha.as_deref(),
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
    assert_eq!(d.fetched_at_ms, 200);

    // NEX-75: no checks for the head a known state belongs to keeps that
    // state, with the time it was seen: the host deletes old CI history,
    // it never un-runs a check.
    let none = with_ci(pr(1, 1, "a", 30), None, None);
    cache
        .record_section_fetch(fetch("s", 400, true, vec![none]))
        .await
        .unwrap();
    let kept = summary(&cache, 1, 1).await;
    let d = kept.details.clone().unwrap();
    assert_eq!(
        (d.ci_state, d.ci_at_ms, d.review_decision, d.fetched_at_ms),
        (Some(CiState::Success), 200, None, 400)
    );
    // The approval check answered for the kept state (#658).
    let gone = crate::provider::Waiting {
        node_id: "PR_1_1".into(),
        head_sha: "a".repeat(40),
        ci_state: None,
        ci_known: true,
        waiting: Some(0),
    };
    cache.record_waiting(450, vec![gone]).await.unwrap();
    let kept = summary(&cache, 1, 1).await;
    // An agent record gives the state with its own age: the read's time
    // is newer than the state it kept.
    let vis = crate::records::Visibility::default();
    let row = crate::agent::pr_list_row(&kept, Some(400), 1_000, &vis);
    assert_eq!(row["ci"], "success");
    assert_eq!(row["ci_at_ms"], 200, "when the state was seen");
    assert_eq!(row["facts_read_at_ms"], 400, "the read that kept it");
    // An answer that does not say keeps it too.
    let mut unsure = with_ci(pr(1, 1, "a", 35), None, None);
    unsure.details.as_mut().unwrap().ci_known = false;
    cache
        .record_section_fetch(fetch("s", 450, true, vec![unsure]))
        .await
        .unwrap();
    let d = summary(&cache, 1, 1).await.details.unwrap();
    assert_eq!(
        (d.ci_state, d.ci_known, d.ci_at_ms),
        (Some(CiState::Success), true, 200)
    );
    // A new head starts again: "no checks" is a real answer there, and
    // "does not say" is unknown, never "none".
    let mut moved = with_ci(pr(1, 1, "a", 40), None, None);
    moved.details.as_mut().unwrap().head_sha = Some("b".repeat(40));
    moved.details.as_mut().unwrap().head_at_ms = Some(123);
    cache
        .record_section_fetch(fetch("s", 500, true, vec![moved]))
        .await
        .unwrap();
    let moved = summary(&cache, 1, 1).await;
    let d = moved.details.clone().unwrap();
    assert_eq!((d.ci_state, d.ci_known, d.ci_at_ms), (None, true, 500));
    // Not checked yet: unknown, with the time of the rollup (#658).
    let row = crate::agent::pr_list_row(&moved, Some(500), 1_000, &vis);
    assert_eq!(
        (&row["ci"], &row["ci_unknown"], &row["ci_at_ms"]),
        (&"unknown".into(), &"not_checked".into(), &500.into())
    );
    let checked = crate::provider::Waiting {
        node_id: "PR_1_1".into(),
        head_sha: "b".repeat(40),
        ci_state: None,
        ci_known: true,
        waiting: Some(0),
    };
    cache.record_waiting(550, vec![checked]).await.unwrap();
    let moved = summary(&cache, 1, 1).await;
    let row = crate::agent::pr_list_row(&moved, Some(500), 1_000, &vis);
    assert_eq!(
        (&row["ci"], &row["ci_unknown"], &row["ci_at_ms"]),
        (&"none".into(), &serde_json::Value::Null, &500.into())
    );
    assert_eq!(
        d.head_at_ms,
        Some(123),
        "the head's date is kept for expiry"
    );
    let mut unsure = with_ci(pr(1, 1, "a", 50), None, None);
    let x = unsure.details.as_mut().unwrap();
    x.head_sha = Some("c".repeat(40));
    x.ci_known = false;
    cache
        .record_section_fetch(fetch("s", 600, true, vec![unsure]))
        .await
        .unwrap();
    let d = summary(&cache, 1, 1).await.details.unwrap();
    assert_eq!((d.ci_state, d.ci_known), (None, false));
    assert_eq!(
        d.ci(600),
        crate::ci::CiNow::Unknown(crate::ci::Why::NotRead)
    );
}

/// NEX-90: a review decision or CI the answer did not say is stored and
/// read as unknown, never as "no review required" or "no checks".
#[tokio::test]
async fn what_the_answer_did_not_say_is_stored_as_unknown() {
    let dir = Dir::new("unknown-said");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut p = with_ci(pr(1, 1, "a", 10), None, None);
    let d = p.details.as_mut().unwrap();
    d.review_known = false;
    d.ci_known = false;
    cache
        .record_section_fetch(fetch("s", 100, true, vec![p]))
        .await
        .unwrap();
    let d = summary(&cache, 1, 1).await.details.unwrap();
    assert_eq!(d.review(), None);
    assert_eq!(
        d.ci(100),
        crate::ci::CiNow::Unknown(crate::ci::Why::NotRead)
    );
    // The next answer that says "no review required" is a real none.
    cache
        .record_section_fetch(fetch(
            "s",
            200,
            true,
            vec![with_ci(pr(1, 1, "a", 20), None, None)],
        ))
        .await
        .unwrap();
    let d = summary(&cache, 1, 1).await.details.unwrap();
    assert_eq!(d.review(), Some(None));
    // An update that cannot say replaces it with unknown again.
    let mut p = with_ci(pr(1, 1, "a", 30), None, None);
    p.details.as_mut().unwrap().review_known = false;
    cache
        .record_section_fetch(fetch("s", 300, true, vec![p]))
        .await
        .unwrap();
    assert_eq!(summary(&cache, 1, 1).await.details.unwrap().review(), None);
}

#[tokio::test]
async fn an_older_response_never_overwrites_newer_fields() {
    let dir = Dir::new("older");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "new title", 2_000)]))
        .await
        .unwrap();
    let r = cache
        .record_section_fetch(fetch("s", 200, true, vec![pr(1, 1, "old title", 1_000)]))
        .await
        .unwrap();
    assert_eq!(r.skipped_older, 1);
    let s = summary(&cache, 1, 1).await;
    assert_eq!(
        (s.title.as_str(), s.updated_at_ms, s.fetched_at_ms),
        ("new title", 2_000, 100)
    );
    // It is still a member: the host still lists it.
    assert_eq!(keys(&cache, "s").await, vec![(1, 1)]);
}

/// NEX-25 finding 1: CI does not move `updatedAt`, so details must be ordered
/// by fetch start. An earlier-started fetch written later must not win.
#[tokio::test]
async fn an_older_fetch_never_overwrites_newer_details() {
    let dir = Dir::new("detail-order");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    // Section B started at 200 and saw CI succeed; it is written first.
    let newer = with_ci(pr(1, 1, "a", 10), Some(CiState::Success), None);
    cache
        .record_section_fetch(fetch("b", 200, true, vec![newer]))
        .await
        .unwrap();
    // Section A started earlier (100), saw CI pending, and is written later.
    let older = with_ci(pr(1, 1, "a", 10), Some(CiState::Pending), None);
    cache
        .record_section_fetch(fetch("a", 100, true, vec![older]))
        .await
        .unwrap();

    let d = summary(&cache, 1, 1).await.details.unwrap();
    assert_eq!((d.ci_state, d.fetched_at_ms), (Some(CiState::Success), 200));
    // Both sections still list it.
    assert_eq!(keys(&cache, "a").await, vec![(1, 1)]);
    assert_eq!(keys(&cache, "b").await, vec![(1, 1)]);
}

/// With equal `updatedAt` (one-second resolution), the later-started fetch wins.
#[tokio::test]
async fn equal_update_times_go_to_the_later_fetch() {
    let dir = Dir::new("tie");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 200, true, vec![pr(1, 1, "later", 10)]))
        .await
        .unwrap();
    cache
        .record_section_fetch(fetch("t", 100, true, vec![pr(1, 1, "earlier", 10)]))
        .await
        .unwrap();
    assert_eq!(summary(&cache, 1, 1).await.title, "later");
}

#[tokio::test]
async fn a_partial_fetch_never_removes_members() {
    let dir = Dir::new("partial");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch(
            "s",
            100,
            true,
            vec![pr(1, 1, "a", 10), pr(1, 2, "b", 20)],
        ))
        .await
        .unwrap();

    // Page one only: #2 is missing but must stay.
    let r = cache
        .record_section_fetch(fetch("s", 200, false, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    assert_eq!(r.members_removed, 0);
    assert_eq!(keys(&cache, "s").await, vec![(1, 2), (1, 1)]);

    // A complete fetch without #2 removes it from the section, not the PR row.
    let r = cache
        .record_section_fetch(fetch("s", 300, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    assert_eq!(r.members_removed, 1);
    assert_eq!(keys(&cache, "s").await, vec![(1, 1)]);
    assert!(cache.get_pr(id(1, 2)).await.unwrap().is_some());
}

/// NEX-25 finding 2: membership never depends on comparing wall clocks, so a
/// clock step backwards cannot empty a section.
#[tokio::test]
async fn a_clock_step_backwards_keeps_members() {
    let dir = Dir::new("clock");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    // A fetch whose start time is later than the clock at write time is fine:
    // the members it saw stay.
    let r = cache
        .record_section_fetch(fetch(
            "s",
            5_000,
            true,
            vec![pr(1, 1, "a", 10), pr(1, 2, "b", 20)],
        ))
        .await
        .unwrap();
    assert_eq!(r.members_removed, 0);
    assert_eq!(keys(&cache, "s").await.len(), 2);
}

/// NEX-25 finding 7: a fetch that started before the last successful one is
/// older news and must not undo its membership changes.
#[tokio::test]
async fn an_outdated_fetch_changes_no_membership() {
    let dir = Dir::new("outdated");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    // The newer fetch (started 200) says only #2 is waiting.
    cache
        .record_section_fetch(fetch("s", 200, true, vec![pr(1, 2, "b", 20)]))
        .await
        .unwrap();
    // An older fetch (started 100) that still lists #1 arrives later.
    let r = cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    assert!(r.outdated);
    assert_eq!(keys(&cache, "s").await, vec![(1, 2)]);
    let sync = cache.section("s".into(), 10).await.unwrap().sync.unwrap();
    assert_eq!(sync.last_synced_at_ms, Some(200));
}

/// NEX-25 finding 3: freshness is visible, including for an empty section,
/// and a failure keeps the last good data and its time.
#[tokio::test]
async fn section_freshness_and_failures_are_recorded() {
    let dir = Dir::new("freshness");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    assert_eq!(
        cache.section("s".into(), 10).await.unwrap().sync,
        None,
        "never attempted"
    );

    // An empty, complete result is a real answer.
    let mut empty = fetch("s", 100, true, vec![]);
    empty.total = 0;
    cache.record_section_fetch(empty).await.unwrap();
    let view = cache.section("s".into(), 10).await.unwrap();
    let sync = view.sync.unwrap();
    assert!(view.prs.is_empty());
    assert_eq!(
        (
            sync.last_synced_at_ms,
            sync.last_attempt_at_ms,
            sync.complete,
            sync.total
        ),
        (Some(100), 100, Some(true), Some(0))
    );
    assert_eq!(sync.last_error, None);

    // A later failure: data and its time stay, the error shows.
    let err = crate::Error::RateLimited {
        host: "github.com".into(),
        retry_after_secs: 60,
    };
    cache
        .record_section_failure("s".into(), 200, &err, Some(60_200))
        .await
        .unwrap();
    let sync = cache.section("s".into(), 10).await.unwrap().sync.unwrap();
    assert_eq!(
        (sync.last_synced_at_ms, sync.last_attempt_at_ms),
        (Some(100), 200)
    );
    assert_eq!(sync.last_error.as_ref().unwrap().code, "rate_limited");
    // NEX-15: the wait is stored, so a restart or another process waits too.
    assert_eq!(sync.next_allowed_at_ms, Some(60_200));

    // A failure older than the last success is ignored.
    cache
        .record_section_fetch(fetch("s", 300, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    cache
        .record_section_failure("s".into(), 250, &err, Some(60_250))
        .await
        .unwrap();
    let sync = cache.section("s".into(), 10).await.unwrap().sync.unwrap();
    assert_eq!((sync.last_synced_at_ms, sync.last_error), (Some(300), None));
    // A success clears the wait; the older failure does not bring it back.
    assert_eq!(sync.next_allowed_at_ms, None);

    // An incomplete result says so, with the host's total.
    let mut capped = fetch("s", 400, false, vec![pr(1, 1, "a", 10)]);
    capped.total = 1_500;
    cache.record_section_fetch(capped).await.unwrap();
    let sync = cache.section("s".into(), 10).await.unwrap().sync.unwrap();
    assert_eq!((sync.complete, sync.total), (Some(false), Some(1_500)));
}

/// NEX-25 finding 6: the stable key is (repo, number); a changed node ID
/// (older GHES formats) updates the row instead of failing the fetch.
#[tokio::test]
async fn a_changed_node_id_updates_the_same_row() {
    let dir = Dir::new("nodeid");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    let mut renamed = pr(1, 1, "a", 20);
    renamed.node_id = "MDExOlB1bGxSZXF1ZXN0MQ==".into();
    let r = cache
        .record_section_fetch(fetch("s", 200, true, vec![renamed]))
        .await
        .unwrap();
    assert_eq!((r.inserted, r.updated), (0, 1));
    assert_eq!(keys(&cache, "s").await, vec![(1, 1)]);
}

#[tokio::test]
async fn sections_are_independent() {
    let dir = Dir::new("sections");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("a", 100, true, vec![pr(1, 1, "x", 10)]))
        .await
        .unwrap();
    cache
        .record_section_fetch(fetch("b", 100, true, vec![]))
        .await
        .unwrap();
    assert_eq!(keys(&cache, "a").await, vec![(1, 1)]);
    assert!(keys(&cache, "b").await.is_empty());
}

/// NEX-441: search's age is the oldest of what it reads, the landed syncs
/// included: never newer than the oldest data. What was never read is
/// counted, and has no age of its own.
#[tokio::test]
async fn search_age_is_the_oldest_of_what_was_read() {
    let dir = Dir::new("search-age");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    for (key, at) in [("a", 300), ("b", 200)] {
        cache
            .record_section_fetch(fetch(key, at, true, vec![pr(1, 1, "x", 30)]))
            .await
            .unwrap();
    }
    let of = async |keys: &[&str], world: &[u64]| {
        let keys = keys.iter().map(|k| (*k).to_owned()).collect();
        cache.search_age(keys, world.to_vec()).await.unwrap()
    };
    let age = of(&["a", "never", "b"], &[]).await;
    assert_eq!(age.oldest_ms, Some(200));
    assert_eq!((age.sections, age.synced), (3, 2));
    assert_eq!((age.repos, age.unread, age.failing), (0, 0, 0));
    assert_eq!(of(&["never"], &[]).await.oldest_ms, None);
    // The landings of repo 1, read before the sections.
    let landed = crate::landed::RepoLanded {
        repo_db_id: 1,
        branch: Some("main".into()),
        commits: vec![],
        events: vec![],
        runs: vec![],
        rollups: Default::default(),
        sizes: vec![],
        closes: Default::default(),
        run_facts: Default::default(),
        push: None,
        queue: None,
        runs_full: false,
        chain: None,
        releases: None,
        frontier: crate::landed::Frontier::Keep,
        chain_below: None,
    };
    cache.record_landed(landed, 100, 100).await.unwrap();
    let age = of(&["a", "b"], &[1, 2]).await;
    assert_eq!(age.oldest_ms, Some(100), "the landed sync is older");
    assert_eq!((age.repos, age.unread, age.failing), (2, 1, 0));
    // Its next sync fails: the last good one counts, and it is said.
    cache
        .record_landed_failure(1, 400, "boom".into())
        .await
        .unwrap();
    let age = of(&["a", "b"], &[1, 2]).await;
    assert_eq!(age.oldest_ms, Some(100));
    assert_eq!((age.unread, age.failing), (1, 1));
}

/// NEX-405: each section's size for its tab, in the order asked: its
/// status and its rows per repo among the first `limit` the list reads,
/// newest first. A section never synced has no status and no rows.
#[tokio::test]
async fn section_sizes_count_the_rows_the_list_reads_per_repo() {
    let dir = Dir::new("section-sizes");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch(
            "a",
            100,
            true,
            vec![pr(1, 1, "x", 30), pr(2, 2, "y", 20), pr(1, 3, "z", 10)],
        ))
        .await
        .unwrap();
    cache
        .record_section_fetch(fetch("b", 100, false, vec![pr(2, 4, "w", 40)]))
        .await
        .unwrap();
    let keys = ["b", "never", "a"].map(String::from).to_vec();
    let sizes = cache.section_sizes(keys.clone(), 100).await.unwrap();
    let got: Vec<_> = sizes
        .iter()
        .map(|z| (z.key.as_str(), z.repos.clone(), z.rows()))
        .collect();
    let repo = |n: u64, rows: usize| (format!("org/repo{n}"), rows);
    assert_eq!(
        got,
        [
            ("b", vec![repo(2, 1)], 1),
            ("never", vec![], 0),
            ("a", vec![repo(1, 2), repo(2, 1)], 3),
        ]
    );
    assert_eq!(sizes[0].sync.as_ref().unwrap().complete, Some(false));
    assert!(sizes[1].sync.is_none(), "never synced: not known");
    assert_eq!(
        sizes[2].sync,
        cache.section("a".into(), 100).await.unwrap().sync
    );
    // At the list's limit, only the rows the list reads: the newest two.
    let sizes = cache.section_sizes(vec!["a".into()], 2).await.unwrap();
    assert_eq!(sizes[0].repos, [repo(1, 1), repo(2, 1)]);
}

#[tokio::test]
async fn a_failed_write_changes_nothing() {
    let dir = Dir::new("atomic");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();

    // The second record breaks a schema rule (number must be positive), so
    // the whole fetch is rejected: no new row, no member removal, no new
    // sync time.
    let bad = fetch(
        "s",
        200,
        true,
        vec![pr(1, 3, "c", 30), pr(1, 0, "zero", 40)],
    );
    let err = cache.record_section_fetch(bad).await.unwrap_err();
    assert_eq!(err.code(), crate::ErrorCode::Cache);
    assert_eq!(keys(&cache, "s").await, vec![(1, 1)]);
    assert!(cache.get_pr(id(1, 3)).await.unwrap().is_none());
    let sync = cache.section("s".into(), 10).await.unwrap().sync.unwrap();
    assert_eq!(sync.last_synced_at_ms, Some(100));
}

#[tokio::test]
async fn full_text_index_follows_title_changes_only() {
    let dir = Dir::new("fts");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "flaky login", 10)]))
        .await
        .unwrap();
    let count = |q: &'static str| {
        let c = cache.clone();
        async move {
            c.call(move |conn: &mut Connection| {
                let n: i64 = conn
                    .query_row(
                        "SELECT count(*) FROM pr_fts WHERE pr_fts MATCH ?1",
                        [q],
                        |r| r.get(0),
                    )
                    .map_err(|e| crate::Error::cache("fts", e))?;
                conn.execute("INSERT INTO pr_fts (pr_fts) VALUES ('integrity-check')", [])
                    .map_err(|e| crate::Error::cache("fts integrity", e))?;
                Ok(n)
            })
            .await
            .unwrap()
        }
    };
    assert_eq!(count("flaky").await, 1);
    assert_eq!(count("fla*").await, 1);
    cache
        .record_section_fetch(fetch("s", 200, true, vec![pr(1, 1, "flaky login", 20)]))
        .await
        .unwrap();
    assert_eq!(count("flaky").await, 1);
    cache
        .record_section_fetch(fetch("s", 300, true, vec![pr(1, 1, "login race", 30)]))
        .await
        .unwrap();
    assert_eq!(count("flaky").await, 0);
    assert_eq!(count("race").await, 1);
}

#[tokio::test]
async fn retention_keeps_members_and_recently_opened() {
    let dir = Dir::new("retention");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let day = 24 * 60 * 60 * 1000;
    cache
        .record_section_fetch(fetch(
            "s",
            0,
            true,
            vec![pr(1, 1, "a", 1), pr(1, 2, "b", 2), pr(1, 3, "c", 3)],
        ))
        .await
        .unwrap();
    cache
        .record_section_fetch(fetch("s", 1, true, vec![pr(1, 1, "a", 1)]))
        .await
        .unwrap();
    cache.mark_opened(id(1, 2), 20 * day).await.unwrap();

    assert_eq!(
        cache.prune(29 * day, vec!["s".into()]).await.unwrap(),
        0,
        "nothing is old enough yet"
    );
    assert_eq!(
        cache.prune(31 * day, vec!["s".into()]).await.unwrap(),
        1,
        "only #3 expires"
    );
    assert!(
        cache.get_pr(id(1, 1)).await.unwrap().is_some(),
        "member stays"
    );
    assert!(
        cache.get_pr(id(1, 2)).await.unwrap().is_some(),
        "opened recently"
    );
    assert!(cache.get_pr(id(1, 3)).await.unwrap().is_none());
}

/// NEX-36: a section that left the config (removed, or its query
/// changed: the key is the query) loses its members and sync state at the
/// prune, so its PRs age out like any PR in no section. Configured
/// sections and the events claim stay. With no section known, no member
/// leaves.
#[tokio::test]
async fn a_removed_section_leaves_at_the_prune() {
    let dir = Dir::new("retention-removed");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let day = 24 * 60 * 60 * 1000;
    for (key, n) in [("kept", 1), ("gone", 2)] {
        cache
            .record_section_fetch(fetch(key, 0, true, vec![pr(1, n, "t", 1)]))
            .await
            .unwrap();
    }
    assert!(cache.claim_events(0, 10, false).await.unwrap());
    let kept = vec!["kept".to_owned()];
    let view = |key: &str| cache.section(key.into(), 10);

    assert_eq!(cache.prune(day, vec![]).await.unwrap(), 0);
    assert_eq!(view("gone").await.unwrap().prs.len(), 1, "no section known");

    assert_eq!(cache.prune(day, kept.clone()).await.unwrap(), 0, "too new");
    let gone = view("gone").await.unwrap();
    assert!(gone.prs.is_empty() && gone.sync.is_none(), "{gone:?}");
    assert!(
        cache.get_pr(id(1, 2)).await.unwrap().is_some(),
        "the PR stays until the retention ends"
    );

    assert_eq!(cache.prune(31 * day, kept).await.unwrap(), 1);
    assert!(cache.get_pr(id(1, 2)).await.unwrap().is_none());
    let still = view("kept").await.unwrap();
    assert_eq!(still.prs.len(), 1, "a configured section is untouched");
    assert!(still.sync.is_some());
    let events: i64 = cache
        .call(|c| {
            c.query_row(
                "SELECT count(*) FROM sync_state WHERE scope = 'events'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| Error::cache("count", e))
        })
        .await
        .unwrap();
    assert_eq!(events, 1, "the events claim is not a section");
}

/// NEX-100: dropping unseen members keeps rule 6. Only members no fetch
/// saw since the incomplete one leave, and nothing leaves once a newer
/// fetch of the section succeeded.
#[tokio::test]
async fn dropped_members_follow_the_newest_fetch() {
    let dir = Dir::new("drop-members");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let all = vec![pr(1, 1, "a", 1), pr(1, 2, "b", 2), pr(1, 3, "c", 3)];
    cache
        .record_section_fetch(fetch("s", 10, true, all.clone()))
        .await
        .unwrap();
    // An incomplete fetch at 20 saw only #1.
    cache
        .record_section_fetch(fetch("s", 20, false, vec![pr(1, 1, "a", 1)]))
        .await
        .unwrap();
    let unseen = cache.unseen_members("s".into(), 20, 10).await.unwrap();
    let node = |n: u64| pr(1, n, "", 0).node_id;
    let mut sorted = unseen.clone();
    sorted.sort();
    assert_eq!(sorted, [node(2), node(3)]);
    assert_eq!(
        cache.unseen_members("s".into(), 20, 1).await.unwrap().len(),
        1
    );

    let numbers = |cache: &Cache| {
        let cache = cache.clone();
        async move {
            let mut n: Vec<u64> = cache
                .section("s".into(), 10)
                .await
                .unwrap()
                .prs
                .iter()
                .map(|p| p.id.number)
                .collect();
            n.sort_unstable();
            n
        }
    };
    // #2 closed: it leaves. #1 was seen, so naming it changes nothing.
    let left = cache
        .drop_members(
            "s".into(),
            vec![node(1), node(2)],
            20,
            vec![
                (node(1), PrState::Open),
                (node(2), PrState::Closed),
                (node(3), PrState::Open),
            ],
            vec![(node(3), 1_000)],
            21,
        )
        .await
        .unwrap();
    assert_eq!(left, 1);
    assert_eq!(numbers(&cache).await, [1, 3]);
    // The state it read is stored (#661), with nothing else.
    let two = summary(&cache, 1, 2).await;
    assert_eq!((two.state, two.fetched_at_ms), (PrState::Closed, 10));

    // A newer fetch (at 30) succeeded: the check of the fetch at 20 is
    // too old to remove anything.
    cache
        .record_section_fetch(fetch("s", 30, false, vec![pr(1, 1, "a", 1)]))
        .await
        .unwrap();
    let left = cache
        .drop_members("s".into(), vec![node(3)], 20, Vec::new(), Vec::new(), 31)
        .await
        .unwrap();
    assert_eq!(left, 0);
    assert_eq!(numbers(&cache).await, [1, 3]);
}

#[tokio::test]
async fn accounts_never_see_each_other() {
    let dir = Dir::new("accounts");
    let work = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let home = Cache::open(&dir.0, &owner(2, "repo")).unwrap();
    assert_ne!(work.path(), home.path());
    work.record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "private", 10)]))
        .await
        .unwrap();
    assert!(keys(&home, "s").await.is_empty());
    assert!(home.get_pr(id(1, 1)).await.unwrap().is_none());
}

#[tokio::test]
async fn a_scope_change_clears_the_cache_and_a_login_rename_does_not() {
    let dir = Dir::new("scopes");
    {
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        c.record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
    }
    let mut renamed = owner(1, "repo");
    renamed.login = "new-login".into();
    {
        let c = Cache::open(&dir.0, &renamed).unwrap();
        assert_eq!(keys(&c, "s").await, vec![(1, 1)], "a rename keeps data");
    }
    let c = Cache::open(&dir.0, &owner(1, "read:org,repo")).unwrap();
    assert!(
        keys(&c, "s").await.is_empty(),
        "new scopes see different data"
    );
    assert_eq!(
        c.section("s".into(), 1).await.unwrap().sync,
        None,
        "freshness cleared too"
    );
}

#[tokio::test]
async fn an_incompatible_cache_is_rebuilt() {
    let dir = Dir::new("rebuild");
    let path = {
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        c.record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        c.path().to_owned()
    };
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE meta SET value = 'other' WHERE key = 'cache_version'",
        [],
    )
    .unwrap();
    drop(conn);
    let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    assert!(keys(&c, "s").await.is_empty());
    drop(c);
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", 99).unwrap();
    drop(conn);
    assert!(Cache::open(&dir.0, &owner(1, "repo")).is_ok());
}

/// NEX-431: an open says when it rebuilt the cache, so the TUI can say
/// why the lists are empty: a newer ngt's cache after a downgrade, or
/// new token scopes. A first open, a usual open and an upgrade keep the
/// rows and say nothing.
#[tokio::test]
async fn an_open_says_when_it_rebuilt_the_cache() {
    let dir = Dir::new("says-rebuilt");
    let path = {
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        assert_eq!(c.rebuilt(), None, "a first open");
        c.record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        c.path().to_owned()
    };
    wait_until_closed(&path);
    let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    assert_eq!(c.rebuilt(), None, "a usual open");
    drop(c);
    wait_until_closed(&path);

    // The cache as the release before the last step left it.
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(UNDO_82).unwrap();
    conn.pragma_update(None, "user_version", 81).unwrap();
    drop(conn);
    let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    assert_eq!(c.rebuilt(), None, "an upgrade");
    assert_eq!(keys(&c, "s").await, vec![(1, 1)], "an upgrade keeps rows");
    drop(c);
    wait_until_closed(&path);

    // A newer ngt's cache: this one cannot write its newer rules.
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", 999).unwrap();
    drop(conn);
    let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    assert_eq!(c.rebuilt(), Some(Rebuilt::Version));
    assert!(keys(&c, "s").await.is_empty());
    // The next open finds the rebuilt cache as it is.
    let again = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    assert_eq!(again.rebuilt(), None);
    drop((c, again));
    wait_until_closed(&path);

    let c = Cache::open(&dir.0, &owner(1, "read:org,repo")).unwrap();
    assert_eq!(c.rebuilt(), Some(Rebuilt::Owner), "new token scopes");
}

/// #645: a rebuild for other token scopes or after a downgrade keeps the
/// viewer's own triage decisions, which no sync can read again: staged
/// ones, the one a send claimed, snoozes and asks, as they were. It keeps
/// none that this build cannot read, and none of another user.
#[tokio::test]
async fn a_rebuild_keeps_the_viewers_triage_decisions() {
    use crate::triage::Write;
    let dir = Dir::new("rebuild-keeps-triage");
    let issue = |n: u64| -> ngt_proto::IssueId { format!("issue:gh:5:{n}").parse().unwrap() };
    let rows = |path: &Path| -> Vec<String> {
        let conn = Connection::open(path).unwrap();
        let mut out = Vec::new();
        for sql in [
            "SELECT issue_id || ' ' || kind || ' ' || seq || ' ' || decided_at_ms || ' '
                    || coalesce(until_ms, '-') || ' ' || coalesce(fingerprint, '-') || ' '
                    || coalesce(writes_json, '-') FROM issue_triage ORDER BY seq",
            "SELECT issue_id || ' asked ' || asked_at_ms FROM issue_triage_asked",
        ] {
            let mut stmt = conn.prepare(sql).unwrap();
            let read = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
            out.extend(read.map(|r| r.unwrap()));
        }
        out
    };
    let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let path = c.path().to_owned();
    let write = || {
        vec![Write::Comment {
            body: "my words".into(),
            asks_info: false,
        }]
    };
    c.stage_triage(issue(1), "seen".into(), write(), 10)
        .await
        .unwrap();
    c.stage_triage(issue(2), "seen".into(), write(), 20)
        .await
        .unwrap();
    assert!(c.claim_triage(issue(2), 2, 20).await.unwrap(), "a send");
    c.snooze_triage(issue(3), Some((900, "f".into())), 30)
        .await
        .unwrap();
    c.record_triage_ask(issue(4), 40).await.unwrap();
    drop(c);
    wait_until_closed(&path);
    let before = rows(&path);
    assert_eq!(before.len(), 4, "{before:?}");

    let c = Cache::open(&dir.0, &owner(1, "read:org,repo")).unwrap();
    assert_eq!(c.rebuilt(), Some(Rebuilt::Owner));
    assert_eq!(c.triage_staged().await.unwrap().len(), 1);
    drop(c);
    wait_until_closed(&path);
    assert_eq!(rows(&path), before, "other scopes");

    // A newer ngt's cache, with a kind of write this build does not know.
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO issue_triage (issue_id, kind, seq, decided_at_ms, fingerprint, writes_json)
         VALUES ('issue:gh:5:9', 'staged', 99, 50, 'seen', '[{\"later\":1}]')",
        [],
    )
    .unwrap();
    conn.pragma_update(None, "user_version", 999).unwrap();
    drop(conn);
    let c = Cache::open(&dir.0, &owner(1, "read:org,repo")).unwrap();
    assert_eq!(c.rebuilt(), Some(Rebuilt::Version));
    assert_eq!(c.triage_staged().await.unwrap().len(), 1, "it reads");
    drop(c);
    wait_until_closed(&path);
    assert_eq!(rows(&path), before, "a downgrade");

    // The file of another user: nothing of theirs stays.
    let conn = Connection::open(&path).unwrap();
    conn.execute("UPDATE meta SET value = '2' WHERE key = 'user_db_id'", [])
        .unwrap();
    drop(conn);
    let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    assert_eq!(c.rebuilt(), Some(Rebuilt::Owner));
    drop(c);
    wait_until_closed(&path);
    assert!(rows(&path).is_empty(), "another user's rows");
}

/// NEX-108: a rebuild empties the file in place; it never deletes a file
/// another process has open. NEX-125: a handle opened before the rebuild
/// (another process, or the TUI's preload before it connects) then refuses
/// every job. Rows read with the old token's scopes must never reach the
/// new owner's cache, and the old handle must not read the new one.
#[tokio::test]
async fn a_rebuild_shuts_out_every_handle_opened_before_it() {
    let dir = Dir::new("rebuild-in-place");
    let old = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    old.record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    let new = Cache::open(&dir.0, &owner(1, "public_repo")).unwrap();
    assert_ne!(old.built_for(), new.built_for());
    assert!(keys(&new, "s").await.is_empty());
    assert_eq!(new.owner().await.unwrap().scopes, "public_repo");

    // Every kind of job from the old handle: writes, reads, and jobs
    // queued at once. None reaches the new cache.
    let mut private = pr(1, 2, "private", 20);
    private.repo.is_private = true;
    let refused = |r: Result<_>| matches!(r, Err(Error::CacheReplaced));
    assert!(refused(
        old.record_section_fetch(fetch("s", 200, true, vec![private.clone()]))
            .await
            .map(|_| ())
    ));
    let mut private_detail = detail(Vec::new(), Vec::new());
    private_detail.pr = private.clone();
    assert!(refused(old.record_pr_detail(200, private_detail).await));
    assert!(refused(old.section("s".into(), 10).await.map(|_| ())));
    assert!(refused(old.cache_id().await.map(|_| ())));
    assert!(refused(old.owner().await.map(|_| ())));
    let queued: Vec<_> = (0..5)
        .map(|i| {
            let old = old.clone();
            let p = pr(1, 10 + i, "queued", 30);
            tokio::spawn(async move {
                old.record_section_fetch(fetch("q", 300, true, vec![p]))
                    .await
            })
        })
        .collect();
    for job in queued {
        assert!(refused(job.await.unwrap().map(|_| ())));
    }
    assert!(old.replaced());
    assert!(!new.replaced());
    assert!(
        keys(&new, "s").await.is_empty(),
        "the new cache is unchanged"
    );
    assert!(keys(&new, "q").await.is_empty());

    // The new owner's handles work and share one cache.
    let same = Cache::open(&dir.0, &owner(1, "public_repo")).unwrap();
    assert_eq!(same.built_for(), new.built_for());
    new.record_section_fetch(fetch("s", 400, true, vec![pr(1, 3, "b", 40)]))
        .await
        .unwrap();
    assert_eq!(keys(&same, "s").await, vec![(1, 3)], "one file for both");
}

/// NEX-108: commands that fetch nothing never create or rebuild a cache:
/// they could not fill it again. A missing, other-scope or newer cache is
/// "not found" with a hint, and the file stays exactly as it was.
#[tokio::test]
async fn open_existing_never_creates_or_rebuilds() {
    let dir = Dir::new("open-existing");
    let me = owner(1, "repo");
    let missing = Cache::open_existing(&dir.0, &me).err().expect("no cache");
    assert_eq!(missing.code(), crate::error::ErrorCode::NotFound);
    assert!(
        !Cache::file_path(&dir.0, &me.account).exists(),
        "nothing created"
    );

    let path = {
        let c = Cache::open(&dir.0, &me).unwrap();
        c.record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        c.path().to_owned()
    };
    wait_until_closed(&path);
    {
        let c = Cache::open_existing(&dir.0, &me).unwrap();
        assert_eq!(keys(&c, "s").await, vec![(1, 1)], "this version opens");
    }
    wait_until_closed(&path);
    let other = Cache::open_existing(&dir.0, &owner(1, "read:org,repo"));
    assert!(other.is_err(), "other scopes are refused");

    // A newer ngt's cache.
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE newer (x); PRAGMA user_version = 9999;")
        .unwrap();
    let state = |conn: &Connection| -> (i64, String, i64, i64) {
        (
            conn.query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap(),
            conn.query_row("SELECT value FROM meta WHERE key = 'cache_id'", [], |r| {
                r.get(0)
            })
            .unwrap(),
            conn.query_row("SELECT count(*) FROM pull_requests", [], |r| r.get(0))
                .unwrap(),
            conn.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name = 'newer'",
                [],
                |r| r.get(0),
            )
            .unwrap(),
        )
    };
    let before = state(&conn);
    drop(conn);
    let newer = Cache::open_existing(&dir.0, &me).err().expect("refused");
    assert_eq!(newer.code(), crate::error::ErrorCode::NotFound);
    let hint = newer.remediation().unwrap();
    assert!(hint.contains("--sync"), "{hint}");
    let conn = Connection::open(&path).unwrap();
    assert_eq!(state(&conn), before, "the newer cache is unchanged");
    assert_eq!(before.0, 9999);
}

#[cfg(unix)]
#[tokio::test]
async fn database_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new("perm");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let db = cache.path().to_owned();
    assert_eq!(mode(&db), 0o600);
    for suffix in ["-wal", "-shm"] {
        let side = PathBuf::from(format!("{}{suffix}", db.display()));
        assert!(side.exists(), "{suffix} exists in WAL mode");
        assert_eq!(mode(&side), 0o600, "{suffix}");
    }
    assert_eq!(mode(db.parent().unwrap()), 0o700);
}

/// NEX-216: opening a current cache changes nothing in it. A foreign key
/// check and an index analysis on every open were most of the cold start
/// (busy cache, cold file: 218 ms against 8 ms). NEX-229: also after a
/// table grew past its statistics: the open that takes them again makes
/// them true, so the next opens write nothing.
#[tokio::test]
async fn opening_a_current_cache_writes_nothing() {
    let dir = Dir::new("open-writes-nothing");
    let me = owner(1, "repo");
    let path = Cache::file_path(&dir.0, &me.account);
    let write = async |prs: u64| {
        let cache = Cache::open(&dir.0, &me).unwrap();
        let prs: Vec<PrRecord> = (1..=prs).map(|n| pr(1, n, "t", n as i64)).collect();
        cache
            .record_section_fetch(fetch("s", 100, true, prs))
            .await
            .unwrap();
        drop(cache);
        wait_until_closed(&path);
    };
    write(20).await;
    // Statistics of 20 PRs: a day old, so the next open takes them.
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE meta SET value = '1' WHERE key = 'optimized_at_ms'",
            [],
        )
        .unwrap();
    drop(Cache::open(&dir.0, &me).unwrap());
    wait_until_closed(&path);
    // Three times the PRs: the next open takes them again, once.
    write(60).await;
    drop(Cache::open(&dir.0, &me).unwrap());
    wait_until_closed(&path);
    // Another connection sees `data_version` change when one commits.
    let watch = Connection::open(Cache::file_path(&dir.0, &me.account)).unwrap();
    let version = |c: &Connection| {
        c.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    let before = version(&watch);
    for _ in 0..3 {
        let cache = Cache::open(&dir.0, &me).unwrap();
        assert_eq!(cache.section("s".into(), 100).await.unwrap().prs.len(), 60);
    }
    assert_eq!(version(&watch), before, "an open wrote to a current cache");
}

/// NEX-216: the statistics are taken again once a day, and when the file
/// has grown a lot since (a first sync fills an empty cache). Never the
/// search indexes' own tables (NEX-32).
#[tokio::test]
async fn statistics_are_taken_again_when_due() {
    let dir = Dir::new("open-statistics");
    let me = owner(1, "repo");
    let path = Cache::file_path(&dir.0, &me.account);
    let meta = |key: &str| -> Option<i64> {
        let conn = Connection::open(&path).unwrap();
        conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| {
            r.get::<_, String>(0)
        })
        .ok()
        .map(|v| v.parse().unwrap())
    };
    // A dropped cache closes on its own threads: wait for it each time.
    let open_close = || {
        drop(Cache::open(&dir.0, &me).unwrap());
        wait_until_closed(&path);
    };
    open_close();
    let first = meta("optimized_at_ms").expect("a new cache takes statistics");
    // Nothing changed: the next open takes none.
    open_close();
    assert_eq!(meta("optimized_at_ms"), Some(first));
    // A day later it does.
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE meta SET value = ?1 WHERE key = 'optimized_at_ms'",
        [(first - 25 * 3_600_000).to_string()],
    )
    .unwrap();
    drop(conn);
    open_close();
    let again = meta("optimized_at_ms").unwrap();
    assert!(again >= first, "taken again: {again} after {first}");
    // A stamp from after a backward clock step is taken again too.
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE meta SET value = ?1 WHERE key = 'optimized_at_ms'",
        [(again + 25 * 3_600_000).to_string()],
    )
    .unwrap();
    drop(conn);
    open_close();
    assert!(meta("optimized_at_ms").unwrap() <= crate::time::now_ms());
    // A file twice the size it had then takes them again too.
    {
        let cache = Cache::open(&dir.0, &me).unwrap();
        let prs: Vec<PrRecord> = (1..=2_000)
            .map(|n| pr(1 + n % 40, n, &"title ".repeat(20), n as i64))
            .collect();
        cache
            .record_section_fetch(fetch("s", 100, true, prs))
            .await
            .unwrap();
    }
    wait_until_closed(&path);
    let pages = meta("optimized_pages").unwrap();
    open_close();
    assert!(
        meta("optimized_pages").unwrap() >= 2 * pages,
        "the grown file took statistics again"
    );
    let conn = Connection::open(&path).unwrap();
    let globs = schema::SEARCH_INDEXES
        .iter()
        .map(|i| format!("tbl GLOB '{i}_*'"))
        .collect::<Vec<_>>()
        .join(" OR ");
    let shadows: i64 = conn
        .query_row(
            &format!("SELECT count(*) FROM sqlite_stat1 WHERE {globs}"),
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(shadows, 0, "no statistics of the search indexes' tables");
}

/// NEX-223: statistics are taken again when one table holds more than
/// twice the rows they say, also when the file did not double: PRs can
/// fill most of it while events or landed commits grow 30 times. NEX-229:
/// at three times the rows too, which `optimize` alone leaves unanalyzed.
#[tokio::test]
async fn a_table_that_outgrew_its_statistics_takes_them_again() {
    let dir = Dir::new("open-table-grew");
    let me = owner(1, "repo");
    let path = Cache::file_path(&dir.0, &me.account);
    let meta = |key: &str| -> i64 {
        Connection::open(&path)
            .unwrap()
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
            .parse()
            .unwrap()
    };
    let set = |key: &str, value: i64| {
        Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE meta SET value = ?2 WHERE key = ?1",
                rusqlite::params![key, value.to_string()],
            )
            .unwrap();
    };
    let write = async |from: u64, to: u64| {
        let cache = Cache::open(&dir.0, &me).unwrap();
        let prs: Vec<PrRecord> = (from..=to).map(|n| pr(1, n, "t", n as i64)).collect();
        cache
            .record_section_fetch(fetch("s", 100 + to as i64, false, prs))
            .await
            .unwrap();
        drop(cache);
        wait_until_closed(&path);
    };
    write(1, 20).await;
    // Statistics of 20 PRs: a day old, so this open takes them.
    set("optimized_at_ms", 1);
    drop(Cache::open(&dir.0, &me).unwrap());
    wait_until_closed(&path);
    let known: i64 = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT max(CAST(stat AS INTEGER)) FROM sqlite_stat1 WHERE tbl = 'pull_requests'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(known, 20);
    // Three times the PRs, but the file counts as not grown.
    write(21, 60).await;
    set("optimized_pages", 1_000_000);
    let before = meta("optimized_at_ms");
    std::thread::sleep(std::time::Duration::from_millis(2));
    drop(Cache::open(&dir.0, &me).unwrap());
    wait_until_closed(&path);
    assert!(meta("optimized_at_ms") > before, "taken again");
    let known: i64 = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT max(CAST(stat AS INTEGER)) FROM sqlite_stat1 WHERE tbl = 'pull_requests'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(known, 60, "the grown table was analyzed");
    // Now they are true: the next open takes none.
    let after = meta("optimized_at_ms");
    drop(Cache::open(&dir.0, &me).unwrap());
    wait_until_closed(&path);
    assert_eq!(meta("optimized_at_ms"), after);
}

/// NEX-229 review: a table that grows a little each day, by fewer rows
/// than its statistics count, is analyzed once its inserts pass that
/// count. A daily run where `optimize` analyzes nothing (under ten times
/// the rows) must not move the table's mark.
#[tokio::test]
async fn a_table_that_grows_a_little_each_day_is_analyzed() {
    let dir = Dir::new("open-table-grows-daily");
    let me = owner(1, "repo");
    let path = Cache::file_path(&dir.0, &me.account);
    let a_day_old = || {
        Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE meta SET value = '1' WHERE key = 'optimized_at_ms'",
                [],
            )
            .unwrap();
    };
    let open_close = || {
        drop(Cache::open(&dir.0, &me).unwrap());
        wait_until_closed(&path);
    };
    let write = async |from: u64, to: u64| {
        let cache = Cache::open(&dir.0, &me).unwrap();
        let prs: Vec<PrRecord> = (from..=to).map(|n| pr(1, n, "t", n as i64)).collect();
        cache
            .record_section_fetch(fetch("s", 100 + to as i64, false, prs))
            .await
            .unwrap();
        drop(cache);
        wait_until_closed(&path);
    };
    write(1, 20).await;
    a_day_old();
    open_close();
    // 19 PRs a day, each day's run a day after the last.
    for day in 0..4u64 {
        write(21 + day * 19, 39 + day * 19).await;
        a_day_old();
        open_close();
    }
    let known: i64 = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT max(CAST(stat AS INTEGER)) FROM sqlite_stat1 WHERE tbl = 'pull_requests'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        2 * known >= 96,
        "statistics of {known} PRs for 96: the table was never analyzed"
    );
}

/// NEX-229: a PR that stays in a section keeps its low rowid while the
/// others come and go. The row count stays flat, so the statistics stay
/// true, and an open must not take them again and again.
#[tokio::test]
async fn statistics_settle_while_prs_come_and_go() {
    let dir = Dir::new("open-table-churn");
    let me = owner(1, "repo");
    let path = Cache::file_path(&dir.0, &me.account);
    // PR 1 stays; 100 others replace the last 100, then leave.
    let round = async |r: u64| {
        let cache = Cache::open(&dir.0, &me).unwrap();
        let prs: Vec<PrRecord> = std::iter::once(1)
            .chain(r * 100 + 2..=r * 100 + 101)
            .map(|n| pr(1, n, "t", n as i64))
            .collect();
        cache
            .record_section_fetch(fetch("s", 100 + r as i64, true, prs))
            .await
            .unwrap();
        cache
            .prune(write::RETENTION_MS * 2, vec!["s".into()])
            .await
            .unwrap();
        drop(cache);
        wait_until_closed(&path);
    };
    round(0).await;
    // Statistics of 101 PRs: a day old, so the next open takes them.
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE meta SET value = '1' WHERE key = 'optimized_at_ms'",
            [],
        )
        .unwrap();
    drop(Cache::open(&dir.0, &me).unwrap());
    wait_until_closed(&path);
    for r in 1..=5 {
        round(r).await;
    }
    let (rows, top): (i64, i64) = Connection::open(&path)
        .unwrap()
        .query_row("SELECT count(*), max(pk) FROM pull_requests", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((rows, top), (101, 601), "PR 1 stayed, 500 came and went");
    // At most one open takes them again; then they hold.
    drop(Cache::open(&dir.0, &me).unwrap());
    wait_until_closed(&path);
    let watch = Connection::open(&path).unwrap();
    let version = |c: &Connection| {
        c.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    let before = version(&watch);
    for _ in 0..3 {
        drop(Cache::open(&dir.0, &me).unwrap());
    }
    assert_eq!(version(&watch), before, "an open took statistics again");
}

/// NEX-223: a rebuild empties the file in place and nothing shrinks it;
/// its statistics count the pages that hold data, or the doubling rule
/// never fires after it.
#[tokio::test]
async fn a_rebuilt_cache_counts_the_pages_it_uses() {
    let dir = Dir::new("open-rebuilt-pages");
    let path = Cache::file_path(&dir.0, &owner(1, "repo").account);
    {
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        // Enough data to outweigh the empty schema four times over: each
        // schema step adds empty pages (step 74's issue tables: 176).
        let prs: Vec<PrRecord> = (1..=2_000)
            .map(|n| pr(1 + n % 40, n, &"title ".repeat(60), n as i64))
            .collect();
        cache
            .record_section_fetch(fetch("s", 100, true, prs))
            .await
            .unwrap();
    }
    wait_until_closed(&path);
    // Other token scopes: rebuilt in place.
    drop(Cache::open(&dir.0, &owner(1, "repo,read:org")).unwrap());
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    let pages: i64 = conn
        .query_row("PRAGMA page_count", [], |r| r.get(0))
        .unwrap();
    let recorded: i64 = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'optimized_pages'",
            [],
            |r| r.get::<_, String>(0),
        )
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        recorded * 4 < pages,
        "recorded {recorded} of {pages} pages after the rebuild"
    );
}

/// Wall clock: CI runs it alone, after the other tests (NEX-54). Beside
/// them it shares the CPU, and shared runners vary.
#[tokio::test]
#[ignore = "wall clock: CI runs it alone after the other tests"]
async fn opening_and_listing_two_thousand_prs_is_fast() {
    let dir = Dir::new("perf");
    {
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let prs: Vec<PrRecord> = (1..=2_000)
            .map(|n| pr(1 + n % 40, n, "title", n as i64))
            .collect();
        cache
            .record_section_fetch(fetch("s", 100, true, prs))
            .await
            .unwrap();
    }
    let mut times = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let view = cache.section("s".into(), 50).await.unwrap();
        times.push(start.elapsed());
        assert_eq!(view.prs.len(), 50);
        assert_eq!(view.prs[0].id.number, 2_000, "newest update first");
    }
    times.sort();
    let median = times[2];
    // About 3 ms on an M-series laptop. The cold start budget is 100 ms;
    // 20 ms leaves room for a slower runner and still catches a 5x
    // regression.
    assert!(
        median.as_millis() < 20,
        "open + first 50 rows took {median:?}"
    );
}

/// NEX-32, wall clock: a search over 10,000 PRs with 4 KB bodies (the
/// size of cli/cli's, templates included) answers while the user types.
/// Words follow Zipf's law over 2,000 words, as text does; each query
/// term sits at the rank that gives the share of PRs it has in cli/cli
/// (`token` in about 11%, `the` in almost all). CI runs it alone.
#[tokio::test]
#[ignore = "wall clock: CI runs it alone after the other tests"]
async fn searching_ten_thousand_prs_is_fast() {
    const VOCAB: usize = 2_000;
    // Query terms at fixed ranks; every other rank is a filler word.
    const PLACED: &[(usize, &str)] = &[
        (0, "the"),
        (1, "a"),
        (2, "to"),
        (3, "fix"),
        (30, "gh"),
        (400, "token"),
        (500, "login"),
        (700, "refresh"),
        (900, "flaky"),
        (1_200, "codespaces"),
    ];
    // Fillers are letters picked at random, 3 to 9 of them: repeated
    // fillers such as `word17` share trigrams no real text shares, and
    // made writes 30 times slower than cli/cli's text.
    let mut letters: u64 = 7;
    let vocab: Vec<String> = (0..VOCAB)
        .map(|r| match PLACED.iter().find(|(at, _)| *at == r) {
            Some((_, w)) => (*w).to_owned(),
            None => {
                let mut next = || {
                    letters = letters.wrapping_mul(6364136223846793005).wrapping_add(1);
                    (letters >> 33) as usize
                };
                let len = 3 + next() % 7;
                (0..len)
                    .map(|_| (b'a' + (next() % 26) as u8) as char)
                    .collect()
            }
        })
        .collect();
    let mut cumulative = Vec::with_capacity(VOCAB);
    let mut sum = 0.0;
    for r in 0..VOCAB {
        sum += 1.0 / (r as f64 + 1.0);
        cumulative.push(sum);
    }
    let mut seed: u64 = 42;
    let mut word = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let x = (seed >> 11) as f64 / (1u64 << 53) as f64 * sum;
        vocab[cumulative.partition_point(|&c| c < x).min(VOCAB - 1)].as_str()
    };
    let mut make = |n: u64, at: i64| {
        let title: Vec<&str> = (0..6).map(|_| word()).collect();
        let mut p = pr(1 + n % 40, n, &title.join(" "), at);
        p.body = (0..600).map(|_| word()).collect::<Vec<_>>().join(" ");
        p
    };
    let dir = Dir::new("search-perf");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let prs: Vec<PrRecord> = (1..=10_000).map(|n| make(n, n as i64)).collect();
    cache
        .record_section_fetch(fetch("s", 100, true, prs))
        .await
        .unwrap();
    // Both indexes make writes dearer: a sync that changes 50 PRs in a
    // full cache must stay short, as it holds the cache thread. FTS5
    // merges index segments in some writes and not in others, so one
    // write can take twice as long as the next, and a runner can stall
    // for most of a second: the gate takes a median (NEX-137). The load
    // above stores 10,000 PRs in one write, which no sync does, and
    // FTS5 pays its merges in the writes after it: here the 4th to 6th
    // write 3,000 to 7,000 pages, against 700 to 2,000 in the others.
    // So the gate takes the median of 15, a whole merge cycle; with
    // five, two writes were always slow, and one stall of the runner
    // failed the gate (NEX-307).
    let mut writes = Vec::new();
    for round in 0..15 {
        let changed: Vec<PrRecord> = (1..=50)
            .map(|n| make(n * 7 + round, 20_000 + (round * 100 + n) as i64))
            .collect();
        let start = Instant::now();
        cache
            .record_section_fetch(fetch("s", 200 + round as i64, false, changed))
            .await
            .unwrap();
        writes.push(start.elapsed());
    }
    eprintln!("syncs that change 50 PRs: {writes:?}");
    writes.sort();
    let write = writes[writes.len() / 2];
    // A median of about 140 ms in this debug build; the merge writes
    // take 220 to 450 ms here, 400 ms to 1.9 s on the CI runner
    // (NEX-307). Statistics taken while the index was nearly empty made
    // each write 2.3 s (NEX-32).
    assert!(
        write.as_millis() < 500,
        "a sync of 50 PRs took {write:?} (median of {})",
        writes.len()
    );
    let mut worst = Vec::new();
    for q in [
        "the",
        "token refresh",
        "gh",
        "oken",
        "flaky login",
        "zz9",
        "codespace",
        "re",
        "ab",
    ] {
        let mut times = Vec::new();
        let mut total = 0;
        for _ in 0..5 {
            let start = Instant::now();
            total = cache.search(q.into(), 200).await.unwrap().total;
            times.push(start.elapsed());
        }
        times.sort();
        eprintln!("search {q:?}: {total} PRs, median {:?}", times[2]);
        // Fillers hold no digit: `zz9` is in no PR.
        assert_eq!(total == 0, q == "zz9", "{q}: {total} PRs");
        worst.push((times[2], q));
    }
    worst.sort();
    // NEX-145: the user types while a sync of 50 PRs writes. The session
    // drops each older search; their reads must not run after the write.
    // Measured, not gated: the time from the last key to its answer.
    for round in 0..3 {
        let changed: Vec<PrRecord> = (1..=50)
            .map(|n| make(n * 11 + round, 30_000 + (round * 100 + n) as i64))
            .collect();
        let writer = cache.clone();
        let started = Instant::now();
        let sync = tokio::spawn(async move {
            writer
                .record_section_fetch(fetch("s", 300 + round as i64, false, changed))
                .await
                .map(|_| started.elapsed())
        });
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        for typed in ["t", "to", "tok", "toke", "token", "token r", "token re"] {
            let left = cache.search(typed.into(), 200);
            let _ = tokio::time::timeout(std::time::Duration::ZERO, left).await;
        }
        let key = Instant::now();
        cache.search("token refresh".into(), 200).await.unwrap();
        let answer = key.elapsed();
        let write = sync.await.unwrap().unwrap();
        eprintln!("last key to answer during a 50-PR sync: {answer:?} (the write: {write:?})");
    }
    let (median, q) = worst[worst.len() - 1];
    // At most about 50 ms in this debug build (the snippets are Rust),
    // 30 ms in release. 200 ms leaves room for a slower runner and still
    // catches a 4x regression.
    assert!(median.as_millis() < 200, "search {q:?} took {median:?}");
}

/// Bytes of the database and its WAL, to prove a reader changed nothing.
/// A WAL reader creates empty `-wal` and `-shm` files when they are missing,
/// so a missing WAL counts as empty. The shared-memory file is left out:
/// readers mark their place in it.
fn data_bytes(path: &std::path::Path) -> Vec<u64> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    ["", "-wal"]
        .iter()
        .map(|suffix| {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            let mut h = DefaultHasher::new();
            std::fs::read(PathBuf::from(name))
                .unwrap_or_default()
                .hash(&mut h);
            h.finish()
        })
        .collect()
}

/// Wait until the cache thread has closed the file: its close folds the
/// WAL into the database, which is not a change by the reader.
fn wait_until_closed(path: &std::path::Path) {
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    let wal = PathBuf::from(wal);
    let end = Instant::now() + std::time::Duration::from_secs(5);
    while wal.exists() && Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!wal.exists(), "the cache was not closed");
}

/// NEX-23: doctor reads what the cache says about its owner and freshness,
/// with the app's own handle open or closed, and changes nothing.
#[tokio::test]
async fn inspect_reads_owner_and_freshness_without_changing_the_file() {
    let dir = Dir::new("inspect");
    let cache = Cache::open(&dir.0, &owner(7, "read:org,repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    let err = crate::Error::RateLimited {
        host: "github.com".into(),
        retry_after_secs: 60,
    };
    cache
        .record_section_failure("s".into(), 200, &err, None)
        .await
        .unwrap();
    let path = cache.path().to_owned();

    // While the app holds the cache open.
    let before = data_bytes(&path);
    let info = inspect::inspect(&path, false, crate::time::now_ms()).unwrap();
    assert_eq!(data_bytes(&path), before, "inspect changed the file");
    assert_eq!(
        (
            info.host.as_deref(),
            info.user_db_id,
            info.login.as_deref(),
            info.scopes.as_deref()
        ),
        (
            Some("github.com"),
            Some(7),
            Some("user7"),
            Some("read:org,repo")
        )
    );
    assert_eq!(info.schema, inspect::SchemaState::Current);
    assert_eq!(
        info.sections,
        vec![inspect::SectionSync {
            section_key: "s".into(),
            last_synced_at_ms: Some(100),
            last_attempt_at_ms: Some(200),
            last_error_code: Some("rate_limited".into()),
            hidden: None,
        }]
    );
    assert!(info.bytes > 0);
    assert_eq!(inspect::find(&dir.0), vec![path.clone()]);

    // After the app closed it.
    drop(cache);
    wait_until_closed(&path);
    let before = data_bytes(&path);
    assert_eq!(
        inspect::inspect(&path, false, crate::time::now_ms())
            .unwrap()
            .login
            .as_deref(),
        Some("user7")
    );
    assert_eq!(data_bytes(&path), before, "inspect changed the closed file");
    // Side files the reader created are as private as the database.
    #[cfg(unix)]
    for suffix in ["-wal", "-shm"] {
        use std::os::unix::fs::PermissionsExt;
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        if let Ok(meta) = std::fs::metadata(PathBuf::from(name)) {
            assert_eq!(meta.permissions().mode() & 0o777, 0o600, "{suffix}");
        }
    }
}

/// NEX-23: `Cache::open` rebuilds a file from an incompatible version.
/// Inspecting it reports that and deletes nothing.
#[tokio::test]
async fn inspect_never_rebuilds_an_incompatible_cache() {
    let dir = Dir::new("inspect-old");
    let path = {
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        c.record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        c.path().to_owned()
    };
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", 99).unwrap();
    drop(conn);
    let before = data_bytes(&path);
    let info = inspect::inspect(&path, false, crate::time::now_ms()).unwrap();
    assert_eq!(info.schema, inspect::SchemaState::Incompatible);
    assert!(info.sections.is_empty());
    assert_eq!(data_bytes(&path), before);
}

/// NEX-92: doctor's look finds a planted broken reference and a planted
/// time in the future, and nothing in a sound cache. It changes nothing.
#[tokio::test]
async fn inspect_finds_broken_references_and_future_times() {
    let dir = Dir::new("inspect-integrity");
    let now = crate::time::now_ms();
    let path = {
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        c.record_section_fetch(fetch("s", now - 1_000, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        c.path().to_owned()
    };
    wait_until_closed(&path);
    let sound = inspect::inspect(&path, false, now).unwrap().integrity;
    assert_eq!(
        sound,
        inspect::Integrity {
            check: "quick_check",
            ..inspect::Integrity::default()
        }
    );
    assert_eq!(
        inspect::inspect(&path, true, now).unwrap().integrity.check,
        "integrity_check"
    );

    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(&format!(
        "PRAGMA foreign_keys = OFF;
         INSERT INTO section_members (section_key, pr_pk, first_seen_ms, last_seen_ms)
           VALUES ('s', 9999, 1, 1);
         UPDATE sync_state SET last_attempt_at_ms = {} WHERE scope = 'section:s';",
        now + 24 * 3600 * 1000
    ))
    .unwrap();
    drop(conn);
    let before = data_bytes(&path);
    let found = inspect::inspect(&path, false, now).unwrap().integrity;
    assert!(found.problems.is_empty(), "{found:?}");
    assert_eq!(found.broken_refs, [("section_members".to_owned(), 1)]);
    assert_eq!(
        found.future_times,
        [("sync_state.last_attempt_at_ms".to_owned(), 1)]
    );
    assert_eq!(data_bytes(&path), before, "inspect changes nothing");
}

/// NEX-92: a damaged file is reported as damage, never read as sound.
#[tokio::test]
async fn inspect_reports_a_damaged_file() {
    let dir = Dir::new("inspect-damaged");
    let path = {
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let prs = (1..=200)
            .map(|n| pr(1, n, "a long enough title to fill pages", 10))
            .collect();
        c.record_section_fetch(fetch("s", 100, true, prs))
            .await
            .unwrap();
        c.path().to_owned()
    };
    wait_until_closed(&path);
    // Overwrite the middle of the file: b-tree pages, not the header.
    let mut bytes = std::fs::read(&path).unwrap();
    let mid = bytes.len() / 2;
    for b in &mut bytes[mid..mid + 4096] {
        *b = 0xA5;
    }
    std::fs::write(&path, &bytes).unwrap();
    match inspect::inspect(&path, false, crate::time::now_ms()) {
        Ok(info) => assert!(!info.integrity.problems.is_empty(), "{:?}", info.integrity),
        Err(e) => assert!(e.is_damaged_cache(), "{e:?}"),
    }
}

#[test]
fn find_on_a_missing_root_is_empty() {
    assert!(inspect::find(std::path::Path::new("/nonexistent/ngt-cache")).is_empty());
}

/// NEX-15: only one process wins a sync slot; `r` takes it anyway; an
/// expired claim is free again. A claim alone is no attempt.
#[tokio::test]
async fn sync_slots_have_one_winner() {
    let dir = Dir::new("claim");
    let a = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let b = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    assert!(
        a.claim_sync("s".into(), 1_000, 55_000, false)
            .await
            .unwrap()
    );
    assert!(
        !b.claim_sync("s".into(), 2_000, 56_000, false)
            .await
            .unwrap()
    );
    assert!(
        b.claim_sync("s".into(), 3_000, 57_000, true).await.unwrap(),
        "r forces"
    );
    assert!(
        a.claim_sync("s".into(), 57_000, 111_000, false)
            .await
            .unwrap(),
        "expired"
    );
    let state = b.schedule_state("s".into()).await.unwrap();
    assert_eq!(state.next_due_at_ms, Some(111_000));
    assert_eq!(state.last_attempt_at_ms, None);
    assert_eq!(
        a.section("s".into(), 10).await.unwrap().sync,
        None,
        "never attempted"
    );
}

fn check(key: &str, conclusion: &str) -> CheckRecord {
    CheckRecord {
        app_id: None,
        is_required: None,
        key: key.into(),
        kind: CheckKind::Run,
        name: format!("job {key}"),
        workflow: Some("CI".into()),
        event: None,
        status: Some("COMPLETED".into()),
        conclusion: Some(conclusion.into()),
        started_at_ms: Some(10),
        completed_at_ms: Some(20),
        url: Some("https://example.com/run".into()),
        attempt: None,
        description: None,
    }
}

fn thread(id: &str, resolved: bool, comment_ids: &[u64]) -> ThreadRecord {
    ThreadRecord {
        node_id: id.into(),
        path: "src/lib.rs".into(),
        line: Some(12),
        original_line: Some(12),
        start_line: None,
        diff_side: Some("RIGHT".into()),
        is_resolved: resolved,
        is_outdated: false,
        comments: comment_ids
            .iter()
            .map(|&c| CommentRecord {
                db_id: c,
                author_login: Some("reviewer".into()),
                author_kind: ngt_proto::AuthorKind::User,
                body: format!("comment {c}"),
                created_at_ms: c as i64,
                published_at_ms: None,
                diff_hunk: "@@ -1,3 +1,4 @@\n fn a() {}\n+fn b() {}".into(),
                author_association: None,
                state: None,
                minimized: None,
                minimized_reason: None,
            })
            .collect(),
        comments_total: comment_ids.len() as u64,
        viewer_can_resolve: None,
        viewer_can_unresolve: None,
    }
}

fn detail(checks: Vec<CheckRecord>, threads: Vec<ThreadRecord>) -> PrDetailRecord {
    PrDetailRecord {
        base_oid: None,
        stack_layers: None,
        pr: pr(1, 1, "a", 10),
        merge_oid: None,
        checks_total: checks.len() as u64,
        waiting: Some(Some(0)),
        merge: None,
        checks,
        reviews: vec![ReviewRecord {
            author_login: Some("reviewer".into()),
            author_kind: ngt_proto::AuthorKind::User,
            state: "CHANGES_REQUESTED".into(),
            submitted_at_ms: Some(30),
            body: None,
        }],
        requested_reviewers: vec!["org/team".into()],
        requested_total: 1,
        threads_total: threads.len() as u64,
        thread_commits: Default::default(),
        commits: None,
        threads,
        opinions: None,
        conversation: None,
        life: None,
    }
}

/// The preview preserves every displayed fact and reads no full file list.
#[tokio::test]
async fn preview_reads_match_full_facts_without_loading_files() {
    let dir = Dir::new("preview-projection");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut d = detail(
        vec![check("run:1", "FAILURE")],
        vec![thread("T1", false, &[1])],
    );
    d.pr = on_base(1, 1, HEAD_A, "main", 10);
    d.pr.body = "# Description\n\nA stored description with **facts**.".into();
    cache.record_pr_detail(200, d.clone()).await.unwrap();
    cache
        .record_pr_files(vec![(
            "PR_1_1".into(),
            file_list(HEAD_A, "main", &["src/lib.rs"], 1, 200),
        )])
        .await
        .unwrap();
    let full = cache.get_pr(id(1, 1)).await.unwrap().unwrap();
    assert!(full.files.is_some());
    let expected = PrPreview::from(full);
    assert_eq!(
        cache.get_pr_preview(id(1, 1)).await.unwrap(),
        Some(expected.clone())
    );
    assert_eq!(
        cache
            .get_pr_preview_by_number("org/repo1".into(), 1)
            .await
            .unwrap(),
        Some(expected.clone())
    );
    assert!(cache.get_pr_preview(id(1, 2)).await.unwrap().is_none());
    let mut other_host = id(1, 1);
    other_host.host = Host::parse("elsewhere.example").unwrap();
    assert!(cache.get_pr_preview(other_host).await.unwrap().is_none());
    // The preview must not visit the file-list rows. A full PR read must
    // still report a failure there instead of quietly omitting files.
    let conn = Connection::open(cache.path()).unwrap();
    conn.execute_batch("DROP TABLE pr_file_list_files").unwrap();
    assert!(cache.get_pr(id(1, 1)).await.is_err());
    assert_eq!(
        cache.get_pr_preview(id(1, 1)).await.unwrap(),
        Some(expected.clone())
    );
    assert_eq!(
        cache
            .get_pr_preview_by_number("org/repo1".into(), 1)
            .await
            .unwrap(),
        Some(expected)
    );
    // A failure in facts the preview uses must be reported, too.
    conn.execute_batch("DROP TABLE pr_checks").unwrap();
    assert!(cache.get_pr_preview(id(1, 1)).await.is_err());
}

/// Find needs only a summary, even when body and detail tables cannot be read.
#[tokio::test]
async fn summary_reads_skip_bodies_and_detail() {
    let dir = Dir::new("summary-projection");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_pr_detail(200, detail(vec![check("run:1", "SUCCESS")], vec![]))
        .await
        .unwrap();
    let expected = cache.get_pr(id(1, 1)).await.unwrap().unwrap().summary;
    assert_eq!(
        cache.get_pr_summary(id(1, 1)).await.unwrap(),
        Some(expected.clone())
    );
    let conn = Connection::open(cache.path()).unwrap();
    conn.execute_batch(
        "ALTER TABLE pr_bodies RENAME TO pr_bodies_unused;
        ALTER TABLE pr_checks RENAME TO pr_checks_unused",
    )
    .unwrap();
    assert!(cache.get_pr(id(1, 1)).await.is_err());
    assert_eq!(
        cache.get_pr_summary(id(1, 1)).await.unwrap(),
        Some(expected)
    );
    assert!(cache.get_pr_summary(id(1, 2)).await.unwrap().is_none());
    let mut foreign = id(1, 1);
    foreign.host = Host::parse("elsewhere.example").unwrap();
    assert!(cache.get_pr_summary(foreign).await.unwrap().is_none());
}

async fn stored(cache: &Cache) -> PrDetailView {
    cache
        .get_pr(id(1, 1))
        .await
        .unwrap()
        .unwrap()
        .detail
        .unwrap()
}

/// NEX-94: the prefetch takes the first wanted PR stored with no detail,
/// or with one older than its list row, in the order asked. A current
/// detail, a PR not stored and another host's PR are passed over.
#[tokio::test]
async fn the_prefetch_picks_the_first_pr_whose_detail_is_missing_or_old() {
    let dir = Dir::new("prefetch-pick");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let prs = (1..=4).map(|n| pr(1, n, "a", 10)).collect();
    cache
        .record_section_fetch(fetch("s", 100, true, prs))
        .await
        .unwrap();
    for n in [2, 3, 4] {
        let mut d = detail(vec![], vec![]);
        d.pr = pr(1, n, "a", 10);
        cache.record_pr_detail(200, d).await.unwrap();
    }
    // PR 3 changed on the host after its detail was read.
    cache
        .record_section_fetch(fetch("s", 300, true, vec![pr(1, 3, "a", 20)]))
        .await
        .unwrap();
    let pick = async |ids: &[PrId]| {
        let wants = ids.iter().cloned().map(PrefetchWant::Id).collect();
        cache
            .prefetch_pick(wants, vec![])
            .await
            .unwrap()
            .map(|(_, read)| match read {
                PrefetchRead::Detail { id, node_id } => (id, node_id),
                PrefetchRead::Number => panic!("wanted by ID"),
            })
    };
    assert_eq!(pick(&[id(1, 2), id(1, 4)]).await, None, "both current");
    assert_eq!(
        pick(&[id(1, 2), id(1, 3), id(1, 1)]).await,
        Some((id(1, 3), "PR_1_3".into())),
        "older than its row, and first"
    );
    assert_eq!(
        pick(&[id(1, 2), id(1, 1), id(1, 3)]).await,
        Some((id(1, 1), "PR_1_1".into())),
        "no detail, and first"
    );
    let other_host = PrId {
        host: Host::parse("ghe.corp").unwrap(),
        ..id(1, 3)
    };
    assert_eq!(
        pick(&[id(9, 9), other_host, id(1, 4)]).await,
        None,
        "not stored; another host's"
    );
}

/// NEX-381: a PR wanted by repo and number, as landed and activity name
/// it. One stored is found by its name in any case and read as one by
/// ID is; one not stored is read by number, in the order asked.
#[tokio::test]
async fn the_prefetch_picks_a_pr_by_number() {
    let dir = Dir::new("prefetch-pick-number");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let prs = (1..=3).map(|n| pr(1, n, "a", 10)).collect();
    cache
        .record_section_fetch(fetch("s", 100, true, prs))
        .await
        .unwrap();
    let mut d = detail(vec![], vec![]);
    d.pr = pr(1, 2, "a", 10);
    cache.record_pr_detail(200, d).await.unwrap();
    let name = cache
        .get_pr(id(1, 1))
        .await
        .unwrap()
        .unwrap()
        .summary
        .pr_ref
        .full_name;
    let want = |repo: &str, number| PrefetchWant::Number {
        repo: repo.to_owned(),
        number,
    };
    let pick = async |wants: Vec<PrefetchWant>| cache.prefetch_pick(wants, vec![]).await.unwrap();
    assert_eq!(
        pick(vec![want(&name.to_uppercase(), 2)]).await,
        None,
        "stored and current"
    );
    assert_eq!(
        pick(vec![
            want(&name, 2),
            want(&name.to_uppercase(), 1),
            want(&name, 9)
        ])
        .await,
        Some((
            want(&name.to_uppercase(), 1),
            PrefetchRead::Detail {
                id: id(1, 1),
                node_id: "PR_1_1".into()
            }
        )),
        "stored with no detail, and first"
    );
    assert_eq!(
        pick(vec![want(&name, 2), want(&name, 9), want(&name, 1)]).await,
        Some((want(&name, 9), PrefetchRead::Number)),
        "not stored, and first"
    );
    // Review of #550: a PR another fetch reads is passed over, also when
    // it is wanted by number, so the next one is read.
    assert_eq!(
        cache
            .prefetch_pick(vec![want(&name, 1), want(&name, 9)], vec![id(1, 1)])
            .await
            .unwrap(),
        Some((want(&name, 9), PrefetchRead::Number)),
        "the open PR passed over"
    );
    // With batches (#551): a read by number goes alone, and ends a batch
    // of details, so the rows keep their order.
    let detail = |n| PrefetchRead::Detail {
        id: id(1, n),
        node_id: format!("PR_1_{n}"),
    };
    let picks = async |wants: Vec<PrefetchWant>| cache.prefetch_picks(wants, vec![]).await.unwrap();
    assert_eq!(
        picks(vec![want(&name, 9), want(&name, 1)]).await,
        [(want(&name, 9), PrefetchRead::Number)],
        "alone"
    );
    assert_eq!(
        picks(vec![
            want(&name, 1),
            want(&name, 9),
            PrefetchWant::Id(id(1, 3))
        ])
        .await,
        [(want(&name, 1), detail(1))],
        "a batch ends at a read by number"
    );
}

/// A detail keeps the CI state the row showed with its checks (step 61).
/// A sync that sees the same state moves the row's CI time, not the
/// state, so the checks still describe the row and prefetch leaves them;
/// another state or head reads the detail again. No CI is a state too; a
/// detail stored before ngt kept the state is not read again for it.
#[tokio::test]
async fn a_detail_keeps_the_ci_state_of_its_checks() {
    let dir = Dir::new("detail-ci-state");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let row = |n: u64, ci: Option<CiState>| with_ci(pr(1, n, "a", 10), ci, None);
    let rows = |ci: Option<CiState>| vec![row(1, ci), row(2, None)];
    cache
        .record_section_fetch(fetch("s", 100, true, rows(Some(CiState::Success))))
        .await
        .unwrap();
    for (n, ci) in [(1, Some(CiState::Success)), (2, None)] {
        let mut d = detail(vec![check("run:1", "SUCCESS")], vec![]);
        d.pr = row(n, ci);
        cache.record_pr_detail(200, d).await.unwrap();
    }
    let pick = async || {
        cache
            .prefetch_pick(
                vec![PrefetchWant::Id(id(1, 1)), PrefetchWant::Id(id(1, 2))],
                vec![],
            )
            .await
            .unwrap()
            .map(|(want, _)| match want {
                PrefetchWant::Id(id) => id.number,
                PrefetchWant::Number { .. } => panic!("wanted by ID"),
            })
    };
    let state = async |n| cache.get_pr(id(1, n)).await.unwrap().unwrap();
    assert_eq!(
        state(1).await.detail.unwrap().ci_state,
        Some(Some(CiState::Success))
    );
    assert_eq!(state(2).await.detail.unwrap().ci_state, Some(None), "no CI");

    cache
        .record_section_fetch(fetch("s", 300, true, rows(Some(CiState::Success))))
        .await
        .unwrap();
    let v = state(1).await;
    let (r, d) = (v.summary.details.unwrap(), v.detail.unwrap());
    assert!(
        r.ci_at_ms > d.checks_at_ms,
        "the sync moved the row's CI time"
    );
    assert_eq!(d.ci_state, Some(r.ci_state), "not its state");
    assert_eq!(pick().await, None, "both details still describe their rows");

    cache
        .record_section_fetch(fetch("s", 400, true, rows(Some(CiState::Failure))))
        .await
        .unwrap();
    assert_eq!(pick().await, Some(1), "CI failed since: read again");
    let conn = Connection::open(cache.path()).unwrap();
    conn.execute("UPDATE pr_detail_state SET ci_state = NULL", [])
        .unwrap();
    assert_eq!(pick().await, None, "not kept: the times decide");
    let mut pushed = row(2, None);
    pushed.details.as_mut().unwrap().head_sha = Some("b".repeat(40));
    cache
        .record_section_fetch(fetch(
            "s",
            500,
            true,
            vec![row(1, Some(CiState::Failure)), pushed],
        ))
        .await
        .unwrap();
    assert_eq!(pick().await, Some(2), "another head");
}

/// NEX-263: each finished run a detail read goes into the repo's check
/// history; a check's median is over the runs of its name and workflow
/// that passed on other heads, from 3 runs on. The PR's own head, failed
/// runs, statuses and runs older than 30 days do not count.
#[tokio::test]
async fn a_check_shows_against_the_median_of_its_passing_runs() {
    use crate::cache::read::CheckMedian;
    const NOW: i64 = 1_800_000_000_000;
    const DAY: i64 = 86_400_000;
    let dir = Dir::new("check-medians");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let run = |key: &str, name: &str, conclusion: &str, end: i64, ms: i64| CheckRecord {
        name: name.into(),
        started_at_ms: Some(end - ms),
        completed_at_ms: Some(end),
        ..check(key, conclusion)
    };
    let at = |number: u64, head: char, checks: Vec<CheckRecord>| {
        let mut d = detail(checks, vec![]);
        d.pr = with_ci(pr(1, number, "a", 10), None, None);
        d.pr.details.as_mut().unwrap().head_sha = Some(head.to_string().repeat(40));
        d
    };
    let older = at(
        2,
        'b',
        vec![
            run("run:1", "build", "SUCCESS", NOW - 2 * DAY, 100_000),
            run("run:2", "build", "SUCCESS", NOW - DAY, 300_000),
            run("run:3", "build", "FAILURE", NOW - DAY, 600_000),
            run("run:4", "lint", "SUCCESS", NOW - DAY, 10_000),
            // Past the 30 days before the read: not counted.
            run("run:5", "build", "SUCCESS", NOW - 40 * DAY, 9_000_000),
        ],
    );
    cache.record_pr_detail(NOW - DAY, older).await.unwrap();
    let other = at(
        3,
        'c',
        vec![
            run("run:6", "build", "SUCCESS", NOW - 3 * DAY, 200_000),
            run("run:7", "lint", "SUCCESS", NOW - 3 * DAY, 20_000),
        ],
    );
    cache.record_pr_detail(NOW - DAY, other).await.unwrap();
    let mut status = check("status:S", "SUCCESS");
    status.kind = CheckKind::Status;
    status.name = "build".into();
    let mine = at(
        1,
        'a',
        vec![
            // Its own head's run: not part of its median.
            run("run:8", "build", "SUCCESS", NOW, 5_000_000),
            run("run:9", "lint", "SUCCESS", NOW, 1_000),
            status,
        ],
    );
    cache.record_pr_detail(NOW, mine).await.unwrap();
    let d = stored(&cache).await;
    let by: Vec<(&str, Option<CheckMedian>)> = d
        .checks
        .iter()
        .map(|c| c.name.as_str())
        .zip(d.check_medians.iter().copied())
        .collect();
    assert_eq!(
        by,
        [
            (
                "build",
                Some(CheckMedian {
                    ms: 200_000,
                    runs: 3
                })
            ),
            ("build", None),
            ("lint", None),
        ],
        "a status has none; lint has 2 runs on other heads"
    );
}

/// Review of #629 (NEX-396): two apps report `build` (no workflow). Each
/// app's check shows against its own app's runs; a check with no app
/// (a private app) against the runs with no app. An Actions job is keyed
/// by its workflow: runs stored before ngt read apps still count for it.
#[tokio::test]
async fn each_apps_check_shows_against_its_own_median() {
    use crate::cache::read::CheckMedian;
    const NOW: i64 = 1_800_000_000_000;
    const DAY: i64 = 86_400_000;
    let dir = Dir::new("check-medians-apps");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let run = |key: &str, app: Option<u64>, workflow: Option<&str>, ms: i64| CheckRecord {
        name: "build".into(),
        workflow: workflow.map(Into::into),
        app_id: app,
        started_at_ms: Some(NOW - DAY - ms),
        completed_at_ms: Some(NOW - DAY),
        ..check(key, "SUCCESS")
    };
    let at = |number: u64, head: char, checks: Vec<CheckRecord>| {
        let mut d = detail(checks, vec![]);
        d.pr = with_ci(pr(1, number, "a", 10), None, None);
        d.pr.details.as_mut().unwrap().head_sha = Some(head.to_string().repeat(40));
        d
    };
    let mut others = Vec::new();
    for i in 0..3 {
        others.push(run(&format!("run:{}", 10 + i), Some(257_293), None, 1_000));
        others.push(run(&format!("run:{}", 20 + i), Some(156_372), None, 9_000));
        others.push(run(&format!("run:{}", 30 + i), None, None, 50_000));
        // Stored before ngt read apps.
        others.push(run(&format!("run:{}", 40 + i), None, Some("CI"), 7_000));
    }
    cache
        .record_pr_detail(NOW - DAY, at(2, 'b', others))
        .await
        .unwrap();
    let mine = at(
        1,
        'a',
        vec![
            run("run:1", Some(257_293), None, 1),
            run("run:2", Some(156_372), None, 1),
            run("run:3", None, None, 1),
            run("run:4", Some(15_368), Some("CI"), 1),
        ],
    );
    cache.record_pr_detail(NOW, mine).await.unwrap();
    let d = stored(&cache).await;
    let by: Vec<(&str, Option<i64>)> = d
        .checks
        .iter()
        .map(|c| c.key.as_str())
        .zip(d.check_medians.iter().map(|m| m.map(|m: CheckMedian| m.ms)))
        .collect();
    assert_eq!(
        by,
        [
            ("run:1", Some(1_000)),
            ("run:2", Some(9_000)),
            ("run:3", Some(50_000)),
            ("run:4", Some(7_000)),
        ]
    );
}

/// NEX-26: a detail fetch is stored and read back exactly; never fetched
/// reads as `None` (unknown), not as "no checks".
#[tokio::test]
async fn a_pr_detail_round_trips() {
    let dir = Dir::new("detail");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    assert_eq!(cache.get_pr(id(1, 1)).await.unwrap().unwrap().detail, None);

    let mut d = detail(
        vec![check("run:1", "FAILURE"), check("run:2", "SUCCESS")],
        vec![thread("T_1", false, &[5, 6])],
    );
    d.checks_total = 3; // the host listed more than it sent
    cache.record_pr_detail(200, d.clone()).await.unwrap();
    let got = stored(&cache).await;
    assert_eq!(got.fetched_at_ms, 200);
    assert_eq!(got.checks, d.checks);
    assert_eq!(got.checks_total, 3);
    assert_eq!(got.threads, d.threads);
    assert_eq!(got.reviews, d.reviews);
    assert_eq!(got.requested_reviewers, ["org/team"]);
    assert_eq!(got.opinions, None, "not asked: unknown");
    assert_eq!(
        cache.get_pr(id(1, 1)).await.unwrap().unwrap().node_id,
        "PR_1_1"
    );
}

/// NEX-318: the step that stores when GitHub sent a review comment keeps
/// the comments stored before it. They have no sent time and read as
/// before: sent when they were written. The next detail read stores
/// GitHub's time.
#[tokio::test]
async fn a_comment_stored_before_its_sent_time_reads_as_before() {
    let dir = Dir::new("comment-sent-upgrade");
    let path = {
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        let d = detail(vec![], vec![thread("T_1", false, &[5, 6])]);
        cache.record_pr_detail(200, d).await.unwrap();
        cache.path().to_owned()
    };
    wait_until_closed(&path);
    // The cache as the release before the step left it.
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(UNDO_76).unwrap();
    conn.execute_batch(
        "ALTER TABLE review_comments DROP COLUMN published_at_ms;
         PRAGMA user_version = 74;",
    )
    .unwrap();
    drop(conn);
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let times = |d: PrDetailView| -> Vec<(i64, Option<i64>, i64)> {
        d.threads[0]
            .comments
            .iter()
            .map(|c| (c.created_at_ms, c.published_at_ms, c.sent_at_ms()))
            .collect()
    };
    assert_eq!(times(stored(&cache).await), [(5, None, 5), (6, None, 6)]);
    let mut d = detail(vec![], vec![thread("T_1", false, &[5, 6])]);
    d.threads[0].comments[0].published_at_ms = Some(40);
    cache.record_pr_detail(300, d).await.unwrap();
    assert_eq!(
        times(stored(&cache).await),
        [(5, Some(40), 40), (6, None, 6)]
    );
}

/// NEX-406: the step that stores a check's attempt and description keeps
/// the checks stored before it, with neither (`null`, never a guess);
/// the next detail read stores them. The schema refuses an attempt below
/// 1 or on a commit status, and a refused write leaves the stored detail
/// as it was.
#[tokio::test]
async fn a_check_stored_before_its_attempt_reads_with_none() {
    let dir = Dir::new("check-attempt-upgrade");
    let path = {
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        let d = detail(vec![check("run:1", "FAILURE")], vec![]);
        cache.record_pr_detail(200, d).await.unwrap();
        cache.path().to_owned()
    };
    wait_until_closed(&path);
    // The cache as the release before the step left it.
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(UNDO_77).unwrap();
    conn.execute_batch("PRAGMA user_version = 76;").unwrap();
    drop(conn);
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let facts = |d: PrDetailView| -> Vec<(Option<u32>, Option<String>)> {
        d.checks
            .iter()
            .map(|c| (c.attempt, c.description.clone()))
            .collect()
    };
    assert_eq!(facts(stored(&cache).await), [(None, None)]);
    let mut c = check("run:1", "FAILURE");
    c.attempt = Some(2);
    c.description = Some("2 tests failed".into());
    cache
        .record_pr_detail(300, detail(vec![c.clone()], vec![]))
        .await
        .unwrap();
    let good = [(Some(2), Some("2 tests failed".to_owned()))];
    assert_eq!(facts(stored(&cache).await), good);
    for bad in [
        CheckRecord {
            attempt: Some(0),
            ..c.clone()
        },
        CheckRecord {
            key: "status:ci/legacy".into(),
            kind: CheckKind::Status,
            ..c.clone()
        },
    ] {
        let refused = cache
            .record_pr_detail(400, detail(vec![bad.clone()], vec![]))
            .await;
        assert!(refused.is_err(), "{bad:?}");
        assert_eq!(facts(stored(&cache).await), good);
    }
}

/// NEX-396: step 85 stores the app of a check run, in `pr_checks` and
/// `check_history`. A check stored before it reads with no app (`null`,
/// never a guess), so `ci failures` matches it by name; the next detail
/// read stores the app. The schema refuses an app ID of 0 or on a commit
/// status, and a refused write leaves the stored detail as it was.
#[tokio::test]
async fn a_check_stored_before_its_app_reads_with_none() {
    const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let dir = Dir::new("check-app-upgrade");
    let at = |c: CheckRecord| {
        let mut d = detail(vec![c], vec![]);
        d.pr = with_ci(pr(1, 1, "a", 10), None, None);
        d.pr.details.as_mut().unwrap().head_sha = Some(HEAD.into());
        d
    };
    let mut c = check("run:1", "FAILURE");
    c.workflow = None;
    c.app_id = Some(257_293);
    let path = {
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        cache.record_pr_detail(200, at(c.clone())).await.unwrap();
        cache.path().to_owned()
    };
    wait_until_closed(&path);
    // The cache as the release before the step left it.
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(UNDO_85).unwrap();
    conn.execute_batch("PRAGMA user_version = 84;").unwrap();
    drop(conn);
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let apps =
        |d: PrDetailView| -> Vec<Option<u64>> { d.checks.iter().map(|c| c.app_id).collect() };
    let history = || async {
        let runs = cache.check_runs(1, vec![HEAD.into()]).await.unwrap();
        runs.iter().map(|r| r.app_id).collect::<Vec<_>>()
    };
    assert_eq!(apps(stored(&cache).await), [None]);
    assert_eq!(history().await, [None]);
    cache.record_pr_detail(300, at(c.clone())).await.unwrap();
    assert_eq!(apps(stored(&cache).await), [Some(257_293)]);
    assert_eq!(history().await, [Some(257_293)]);
    for bad in [
        CheckRecord {
            app_id: Some(0),
            ..c.clone()
        },
        CheckRecord {
            key: "status:ci/legacy".into(),
            kind: CheckKind::Status,
            ..c.clone()
        },
    ] {
        let refused = cache.record_pr_detail(400, at(bad.clone())).await;
        assert!(refused.is_err(), "{bad:?}");
        assert_eq!(apps(stored(&cache).await), [Some(257_293)]);
    }
}

/// #634: step 86 stores GitHub's `isRequired` of each check. A check
/// stored before it reads `None` (not asked), so `merge` falls back to
/// the rules. A read that did not ask (a background batch) keeps the
/// stored answer of the same check; a read that asked replaces it. The
/// schema refuses any value but 0, 1 and NULL.
#[tokio::test]
async fn a_check_keeps_github_s_required_word_until_asked_again() {
    const HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let dir = Dir::new("check-is-required");
    let at = |checks: Vec<CheckRecord>| {
        let mut d = detail(checks, vec![]);
        d.pr = with_ci(pr(1, 1, "a", 10), None, None);
        d.pr.details.as_mut().unwrap().head_sha = Some(HEAD.into());
        d
    };
    let marked = |key: &str, is: Option<bool>| CheckRecord {
        is_required: is,
        ..check(key, "SUCCESS")
    };
    let path = {
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        cache
            .record_pr_detail(200, at(vec![marked("run:1", None)]))
            .await
            .unwrap();
        cache.path().to_owned()
    };
    wait_until_closed(&path);
    // The cache as the release before the step left it.
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(UNDO_86).unwrap();
    conn.execute_batch("PRAGMA user_version = 85;").unwrap();
    drop(conn);
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let words = |d: PrDetailView| -> Vec<(String, Option<bool>)> {
        d.checks
            .iter()
            .map(|c| (c.key.clone(), c.is_required))
            .collect()
    };
    let want = |v: &[(&str, Option<bool>)]| -> Vec<(String, Option<bool>)> {
        v.iter().map(|(k, w)| ((*k).to_owned(), *w)).collect()
    };
    assert_eq!(words(stored(&cache).await), want(&[("run:1", None)]));
    // A read that asked.
    cache
        .record_pr_detail(
            300,
            at(vec![
                marked("run:1", Some(true)),
                marked("run:2", Some(false)),
                marked("run:3", None),
            ]),
        )
        .await
        .unwrap();
    let asked = want(&[
        ("run:1", Some(true)),
        ("run:2", Some(false)),
        ("run:3", None),
    ]);
    assert_eq!(words(stored(&cache).await), asked);
    // A read that did not ask keeps each stored answer; a new check
    // stays not asked.
    cache
        .record_pr_detail(
            400,
            at(vec![
                marked("run:1", None),
                marked("run:2", None),
                marked("run:4", None),
            ]),
        )
        .await
        .unwrap();
    assert_eq!(
        words(stored(&cache).await),
        want(&[
            ("run:1", Some(true)),
            ("run:2", Some(false)),
            ("run:4", None)
        ])
    );
    // A read that asked again replaces the answer.
    cache
        .record_pr_detail(
            500,
            at(vec![
                marked("run:1", Some(false)),
                marked("run:2", Some(true)),
            ]),
        )
        .await
        .unwrap();
    assert_eq!(
        words(stored(&cache).await),
        want(&[("run:1", Some(false)), ("run:2", Some(true))])
    );
    drop(cache);
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    let refused = conn.execute("UPDATE pr_checks SET is_required = 2", []);
    assert!(refused.is_err(), "{refused:?}");
}

/// Review of #636: GitHub's `isRequired` depends on the base branch and
/// its rules. A stacked PR retargeted from `feature-a` (no rules) to
/// `main` (requires `build`) keeps its runs, but a kept 0 would say
/// "not required" against the new rules. A read that did not ask keeps
/// a stored answer only for the same base and the same rules; else the
/// check reads `None`, and the rules decide.
#[tokio::test]
async fn a_kept_required_word_needs_the_same_base_and_rules() {
    use crate::merge::{BaseRules, MergeFacts};
    const HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";
    let dir = Dir::new("check-is-required-base");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    let rules = |names: &[&str]| MergeFacts {
        state: Some("BLOCKED".into()),
        rules: Some(BaseRules {
            required_checks: names.iter().map(|n| (*n).to_owned()).collect(),
            complete: true,
            ..BaseRules::default()
        }),
        ..MergeFacts::default()
    };
    let at = |base: &str, merge: MergeFacts, is: Option<bool>| {
        let mut d = detail(
            vec![CheckRecord {
                is_required: is,
                ..check("run:1", "SUCCESS")
            }],
            vec![],
        );
        d.pr = with_ci(pr(1, 1, "a", 10), None, None);
        let x = d.pr.details.as_mut().unwrap();
        x.head_sha = Some(HEAD.into());
        x.base_ref = Some(base.into());
        d.merge = Some(merge);
        d
    };
    let word = |d: PrDetailView| d.checks[0].is_required;
    // Asked on `feature-a`: not required.
    cache
        .record_pr_detail(200, at("feature-a", rules(&[]), Some(false)))
        .await
        .unwrap();
    // The same base and rules, not asked: kept.
    cache
        .record_pr_detail(300, at("feature-a", rules(&[]), None))
        .await
        .unwrap();
    assert_eq!(word(stored(&cache).await), Some(false));
    // Retargeted to `main`, not asked: the rules decide.
    cache
        .record_pr_detail(400, at("main", rules(&["build"]), None))
        .await
        .unwrap();
    assert_eq!(word(stored(&cache).await), None);
    // Asked on `main`, then the rules change on the same base.
    cache
        .record_pr_detail(500, at("main", rules(&["build"]), Some(true)))
        .await
        .unwrap();
    cache
        .record_pr_detail(600, at("main", rules(&[]), None))
        .await
        .unwrap();
    assert_eq!(word(stored(&cache).await), None);
}

/// #418: a detail read keeps threads and comments by their host IDs. An
/// unchanged read moves only the freshness, and a change to a thread or
/// comment that is not a body writes no search index; an edited body
/// re-indexes that comment alone. Added and gone rows still follow the
/// read, and both indexes stay true to the comments (FTS5
/// `integrity-check` with `rank = 1`).
#[tokio::test]
async fn a_detail_read_reindexes_only_the_comments_that_changed() {
    let dir = Dir::new("detail-threads-kept");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    let mut d = detail(
        vec![],
        vec![thread("T_1", false, &[5, 6]), thread("T_2", false, &[7])],
    );
    d.threads[0].comments[0].body = "The mutex is held across the await".into();
    cache.record_pr_detail(200, d.clone()).await.unwrap();

    let conn = Connection::open(cache.path()).unwrap();
    // Every FTS5 write adds or changes segment rows in its `_data` table.
    let index = |conn: &Connection| -> Vec<(String, i64, Vec<u8>)> {
        conn.prepare(
            "SELECT 'fts', id, block FROM comment_fts_data
             UNION ALL SELECT 'trigram', id, block FROM comment_trigram_data ORDER BY 1, 2",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
    };
    let found = |conn: &Connection, term: &str| -> (Vec<i64>, Vec<i64>) {
        let ids = |sql: &str| -> Vec<i64> {
            conn.prepare(sql)
                .unwrap()
                .query_map([format!("\"{term}\"")], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        (
            ids("SELECT rowid FROM comment_fts WHERE comment_fts MATCH ?1 ORDER BY rowid"),
            ids("SELECT rowid FROM comment_trigram WHERE comment_trigram MATCH ?1 ORDER BY rowid"),
        )
    };
    let whole = |conn: &Connection| {
        for table in ["comment_fts", "comment_trigram"] {
            conn.execute(
                &format!("INSERT INTO {table} ({table}, rank) VALUES ('integrity-check', 1)"),
                [],
            )
            .unwrap_or_else(|e| panic!("{table}: {e}"));
        }
    };
    // The upsert writes a row when a column in its list differs: every
    // stored column must be in it.
    for (table, key, columns) in [
        (
            "review_threads",
            "thread_node_id",
            &write::THREAD_COLUMNS[..],
        ),
        (
            "review_comments",
            "comment_db_id",
            &write::COMMENT_COLUMNS[..],
        ),
    ] {
        let mut stored: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info(?1) WHERE name <> ?2 ORDER BY name")
            .unwrap()
            .query_map([table, key], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let mut listed = columns.to_vec();
        listed.sort_unstable();
        stored.sort_unstable();
        assert_eq!(stored, listed, "{table}");
    }
    let before = index(&conn);
    assert_eq!(found(&conn, "mutex"), (vec![5], vec![5]));

    cache.record_pr_detail(300, d.clone()).await.unwrap();
    assert_eq!(
        stored(&cache).await.fetched_at_ms,
        300,
        "the freshness moves"
    );
    assert_eq!(index(&conn), before, "an unchanged read writes no index");

    d.threads[0].is_resolved = true;
    d.threads[0].viewer_can_unresolve = Some(true);
    d.threads[0].comments[1].minimized = Some(true);
    d.threads[0].comments[1].minimized_reason = Some("OUTDATED".into());
    // Every other stored field of a thread and a comment: a field the
    // write leaves out of its "changed" test would be lost.
    let t = &mut d.threads[1];
    t.path = "src/main.rs".into();
    t.line = Some(3);
    t.original_line = Some(2);
    t.start_line = Some(1);
    t.diff_side = Some("LEFT".into());
    t.is_outdated = true;
    t.comments_total = 4;
    t.viewer_can_resolve = Some(false);
    let c = &mut t.comments[0];
    c.author_login = Some("copilot".into());
    c.author_kind = ngt_proto::AuthorKind::Bot;
    c.created_at_ms = 70;
    c.diff_hunk = "@@ -1 +1 @@\n-a\n+b".into();
    c.author_association = Some("MEMBER".into());
    c.state = Some("SUBMITTED".into());
    d.thread_commits.insert("T_2".into(), Some("c".repeat(40)));
    cache.record_pr_detail(400, d.clone()).await.unwrap();
    assert_eq!(stored(&cache).await.threads, d.threads);
    let commit: (i64, Option<String>) = conn
        .query_row(
            "SELECT commit_known, commit_oid FROM review_threads WHERE thread_node_id = 'T_2'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(commit, (1, Some("c".repeat(40))));
    assert_eq!(index(&conn), before, "no body changed");

    d.threads[0].comments[0].body = "The lock is held across the await".into();
    cache.record_pr_detail(500, d.clone()).await.unwrap();
    assert_eq!(stored(&cache).await.threads, d.threads);
    assert_ne!(index(&conn), before, "the edited body is indexed");
    assert_eq!(found(&conn, "mutex"), (vec![], vec![]));
    assert_eq!(found(&conn, "lock"), (vec![5], vec![5]));
    whole(&conn);

    // T_2 is gone, and comment 6 left T_1; T_3 is new.
    d.threads.remove(1);
    d.threads[0].comments.pop();
    d.threads[0].comments_total = 1;
    let mut new = thread("T_3", false, &[8]);
    new.comments[0].body = "A new thread about the cache".into();
    d.threads.push(new);
    cache.record_pr_detail(600, d.clone()).await.unwrap();
    assert_eq!(stored(&cache).await.threads, d.threads);
    let ids: Vec<i64> = conn
        .prepare("SELECT comment_db_id FROM review_comments ORDER BY 1")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(ids, [5, 8]);
    assert_eq!(
        found(&conn, "comment"),
        (vec![], vec![]),
        "6 and 7 left the indexes"
    );
    assert_eq!(found(&conn, "thread"), (vec![8], vec![8]));
    whole(&conn);

    // A read with no threads drops them all, and their comments.
    d.threads.clear();
    cache.record_pr_detail(700, d.clone()).await.unwrap();
    assert!(stored(&cache).await.threads.is_empty());
    assert_eq!(found(&conn, "lock"), (vec![], vec![]));
    whole(&conn);
}

/// NEX-212: a stored row ngt cannot read fails the read with an error
/// that names the part, never its text: `log_text` logs `Internal`
/// messages whole, and the row holds logins.
#[tokio::test]
async fn an_unreadable_row_keeps_its_text_out_of_the_error() {
    let dir = Dir::new("detail-unreadable");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    cache
        .record_pr_detail(200, detail(Vec::new(), Vec::new()))
        .await
        .unwrap();
    rusqlite::Connection::open(cache.path())
        .unwrap()
        .execute_batch(
            r#"UPDATE pr_detail_state SET requested_json = '[{"login":"private-login"}]'"#,
        )
        .unwrap();
    let e = cache.get_pr(id(1, 1)).await.unwrap_err();
    assert!(
        e.log_text().contains("requested reviewers"),
        "{}",
        e.log_text()
    );
    assert!(!e.log_text().contains("private-login"), "{}", e.log_text());
}

/// NEX-238: a failed write names what it stored, never the host's names:
/// `log_text` logs cache errors whole, and repo names, file paths and
/// check keys can be private.
#[tokio::test]
async fn a_failed_write_keeps_host_names_out_of_the_error() {
    let dir = Dir::new("write-error-text");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let secret = |mut p: PrRecord| {
        p.repo.full_name = "secret-org/secret-repo".into();
        p
    };
    let refuse = |table: &str| {
        rusqlite::Connection::open(cache.path())
            .unwrap()
            .execute_batch(&format!(
                "DROP TRIGGER IF EXISTS refuse;
                 CREATE TRIGGER refuse BEFORE INSERT ON {table}
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;"
            ))
            .unwrap();
    };
    let clean = |e: Error, step: &str| {
        let text = e.log_text();
        assert!(!text.contains("secret"), "{step}: {text}");
        text
    };

    // A schema rule refuses the PR (its number must be positive).
    let e = cache
        .record_section_fetch(fetch("s", 100, true, vec![secret(pr(1, 0, "a", 10))]))
        .await
        .unwrap_err();
    assert!(clean(e, "PR").contains("PR #0 of repo 1"));

    cache
        .record_section_fetch(fetch("s", 100, true, vec![secret(pr(1, 1, "a", 10))]))
        .await
        .unwrap();
    refuse("pr_checks");
    let mut d = detail(vec![check("status:secret-check", "SUCCESS")], Vec::new());
    d.pr = secret(d.pr);
    let e = cache.record_pr_detail(200, d).await.unwrap_err();
    assert!(clean(e, "check").contains("refused"));

    refuse("pr_diff_files");
    let diff = crate::diff::PrDiff {
        head_oid: "a".repeat(40),
        base_oid: "b".repeat(40),
        base_ref: None,
        files: vec![crate::diff::FileDiff {
            path: "secret/path.rs".into(),
            previous_path: None,
            status: crate::diff::FileStatus::Modified,
            additions: 1,
            deletions: 0,
            patch: Some("@@ -1 +1,2 @@\n a\n+b".into()),
            blob_oid: None,
        }],
        files_total: 1,
        fetched_at_ms: 300,
        blob_oids_known: true,
    };
    let e = cache.record_pr_diff(id(1, 1), 300, diff).await.unwrap_err();
    assert!(clean(e, "diff file").contains("refused"));

    refuse("repos");
    let repo = RepoRecord {
        db_id: 2,
        node_id: "R_2".into(),
        full_name: "secret-org/other".into(),
        is_private: true,
    };
    let e = cache.record_repo(repo, 400).await.unwrap_err();
    assert!(clean(e, "repo").contains("refused"));
}

/// NEX-151: each reviewer's latest approval or change request, with its
/// text, is stored and read back exactly; an empty text stays empty.
#[tokio::test]
async fn opinionated_reviews_round_trip_with_their_text() {
    let dir = Dir::new("detail-opinions");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut d = detail(vec![], vec![]);
    let review = |who: &str, body: &str| ReviewRecord {
        author_login: Some(who.into()),
        author_kind: ngt_proto::AuthorKind::User,
        state: "APPROVED".into(),
        submitted_at_ms: Some(40),
        body: Some(body.into()),
    };
    d.opinions = Some(crate::cache::Opinionated {
        reviews: vec![
            review("a", "Looks good.\n\nOne nit below."),
            review("b", ""),
        ],
        total: 3,
    });
    cache.record_pr_detail(200, d.clone()).await.unwrap();
    assert_eq!(stored(&cache).await.opinions, d.opinions);
}

/// NEX-151: what reviewers said is stored with the details from the
/// first insert, kept by a fetch that did not ask, and unknown when the
/// answer could not say. With a `null` decision it is what shows.
#[tokio::test]
async fn opinions_are_kept_when_not_asked_and_unknown_when_not_said() {
    use crate::review::{Opinions, ReviewNow};
    let dir = Dir::new("opinions");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let store = |o: Option<Option<Opinions>>, at: i64| {
        let mut p = with_ci(pr(1, 1, "a", 10), Some(CiState::Success), None);
        p.details.as_mut().unwrap().opinions = o;
        fetch("s", at, true, vec![p])
    };
    let approved = Opinions {
        approved: 1,
        changes_requested: 0,
        bots: None,
    };
    let shown = || async { summary(&cache, 1, 1).await.details.unwrap() };
    cache
        .record_section_fetch(store(Some(Some(approved)), 100))
        .await
        .unwrap();
    assert_eq!(shown().await.opinions, Some(approved), "the insert sets it");
    assert_eq!(shown().await.review_now(), ReviewNow::NoDecision(approved));
    cache.record_section_fetch(store(None, 200)).await.unwrap();
    assert_eq!(shown().await.opinions, Some(approved), "not asked keeps it");
    cache
        .record_section_fetch(store(Some(None), 300))
        .await
        .unwrap();
    assert_eq!(shown().await.opinions, None);
    assert_eq!(shown().await.review_now(), ReviewNow::Unknown);
}

const SIZE: crate::cache::Size = crate::cache::Size {
    additions: 120,
    deletions: 30,
    changed_files: 8,
};

fn with_shape(
    mut p: PrRecord,
    size: Option<Option<crate::cache::Size>>,
    mergeable: Option<Option<Mergeable>>,
) -> PrRecord {
    let d = p.details.as_mut().expect("details");
    d.size = size;
    d.mergeable = mergeable;
    p
}

/// NEX-160: size and `mergeable` are stored with the details from the
/// first insert, kept by a fetch that did not ask, unknown when the
/// answer could not say, and an older fetch never replaces them.
#[tokio::test]
async fn size_and_conflicts_are_kept_when_not_asked_and_ordered_by_fetch() {
    let dir = Dir::new("size-mergeable");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let store = |size, mergeable, at: i64| {
        let p = with_ci(pr(1, 1, "a", 10), Some(CiState::Success), None);
        fetch("s", at, true, vec![with_shape(p, size, mergeable)])
    };
    let shown = || async {
        let d = summary(&cache, 1, 1).await.details.unwrap();
        (d.size, d.mergeable)
    };
    let conflicting = Some(Some(Mergeable::Conflicting));
    cache
        .record_section_fetch(store(Some(Some(SIZE)), conflicting, 100))
        .await
        .unwrap();
    assert_eq!(
        shown().await,
        (Some(SIZE), Some((Mergeable::Conflicting, 100))),
        "the insert sets them"
    );
    cache
        .record_section_fetch(store(None, None, 200))
        .await
        .unwrap();
    assert_eq!(
        shown().await,
        (Some(SIZE), Some((Mergeable::Conflicting, 100))),
        "not asked keeps them, with their own fetch time"
    );
    let resolved = Some(Some(Mergeable::Mergeable));
    cache
        .record_section_fetch(store(Some(Some(SIZE)), resolved, 300))
        .await
        .unwrap();
    assert_eq!(shown().await.1, Some((Mergeable::Mergeable, 300)));
    // A fetch that started before the stored one is older news.
    cache
        .record_section_fetch(store(Some(None), conflicting, 250))
        .await
        .unwrap();
    assert_eq!(
        shown().await,
        (Some(SIZE), Some((Mergeable::Mergeable, 300)))
    );
    // GitHub still checking is its own answer; a value new to ngt and a
    // size the answer could not give are unknown.
    let checking = Some(Some(Mergeable::Unknown));
    cache
        .record_section_fetch(store(Some(None), checking, 400))
        .await
        .unwrap();
    assert_eq!(shown().await, (None, Some((Mergeable::Unknown, 400))));
    cache
        .record_section_fetch(store(None, Some(None), 500))
        .await
        .unwrap();
    assert_eq!(shown().await, (None, None));
}

/// NEX-160: a new head makes the stored size and `mergeable` unknown
/// until a fetch reads them for it: they were GitHub's answer for the
/// old head.
#[tokio::test]
async fn a_new_head_makes_stored_size_and_conflicts_unknown() {
    let dir = Dir::new("size-new-head");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let p = with_ci(pr(1, 1, "a", 10), Some(CiState::Success), None);
    let first = with_shape(p, Some(Some(SIZE)), Some(Some(Mergeable::Mergeable)));
    cache
        .record_section_fetch(fetch("s", 100, true, vec![first.clone()]))
        .await
        .unwrap();
    let mut pushed = with_shape(first, None, None);
    pushed.details.as_mut().unwrap().head_sha = Some("b".repeat(40));
    cache
        .record_section_fetch(fetch("s", 200, true, vec![pushed]))
        .await
        .unwrap();
    let d = summary(&cache, 1, 1).await.details.unwrap();
    assert_eq!(d.head_sha, Some("b".repeat(40)));
    assert_eq!((d.size, d.mergeable), (None, None));
}

/// NEX-160: the schema refuses part of a size, a negative count, a state
/// it does not know, and a value with no fetch time.
#[tokio::test]
async fn the_schema_refuses_half_a_size_or_an_unknown_mergeable() {
    let dir = Dir::new("size-schema");
    let path = {
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        c.record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        c.path().to_owned()
    };
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    for bad in [
        "UPDATE pull_requests SET additions = 1, size_at_ms = 1",
        "UPDATE pull_requests SET additions = 1, deletions = 1, changed_files = 1",
        "UPDATE pull_requests SET additions = -1, deletions = 0, changed_files = 0,
                                  size_at_ms = 1",
        "UPDATE pull_requests SET mergeable = 'CONFLICTING', mergeable_at_ms = 1",
        "UPDATE pull_requests SET mergeable = 'conflicting'",
    ] {
        assert!(conn.execute_batch(bad).is_err(), "{bad}");
    }
    conn.execute_batch(
        "UPDATE pull_requests SET additions = 1, deletions = 0, changed_files = 1,
                                  size_at_ms = 1, mergeable = 'unknown', mergeable_at_ms = 1",
    )
    .unwrap();
}

/// NEX-151: the schema refuses half a count and a negative one.
#[tokio::test]
async fn the_schema_refuses_half_or_negative_opinions() {
    let dir = Dir::new("opinions-schema");
    let path = {
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        c.record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        c.path().to_owned()
    };
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    for bad in [
        "UPDATE pull_requests SET approvals = 1",
        "UPDATE pull_requests SET changes_requested = 1",
        "UPDATE pull_requests SET approvals = -1, changes_requested = 0",
    ] {
        assert!(conn.execute_batch(bad).is_err(), "{bad}");
    }
    conn.execute_batch("UPDATE pull_requests SET approvals = 2, changes_requested = 0")
        .unwrap();
}

/// NEX-75: an answer with no checks for the head the stored checks belong
/// to keeps them, with the time they were seen; a new head replaces them.
#[tokio::test]
async fn checks_stay_when_a_later_answer_for_the_head_has_none() {
    let dir = Dir::new("detail-keep-checks");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let at_head = |head: &str, checks| {
        let mut d = detail(checks, vec![]);
        d.pr = with_ci(pr(1, 1, "a", 10), Some(CiState::Success), None);
        d.pr.details.as_mut().unwrap().head_sha = Some(head.repeat(40));
        d
    };
    let first = at_head("a", vec![check("run:1", "SUCCESS")]);
    cache.record_pr_detail(200, first.clone()).await.unwrap();
    cache
        .record_pr_detail(300, at_head("a", vec![]))
        .await
        .unwrap();
    let got = stored(&cache).await;
    assert_eq!(
        (
            got.checks,
            got.checks_total,
            got.checks_at_ms,
            got.fetched_at_ms
        ),
        (first.checks, 1, 200, 300)
    );
    cache
        .record_pr_detail(400, at_head("b", vec![]))
        .await
        .unwrap();
    let got = stored(&cache).await;
    assert_eq!((got.checks.len(), got.checks_at_ms), (0, 400));
}

/// NEX-75: "no checks" holds only while the head is younger than its
/// repo keeps CI history; an unread retention counts as 1 day (NEX-104).
#[test]
fn no_checks_on_an_old_head_is_unknown() {
    use crate::ci::{CiNow, DAY_MS, Retention, Why};
    const NOW: i64 = 1_800_000_000_000;
    let view = |head_ago: Option<i64>, retention| PrDetailsView {
        stack: None,
        read_by_viewer: None,
        review_decision: None,
        ci_state: None,
        head_sha: Some("a".repeat(40)),
        base_ref: None,
        head_ref: None,
        fetched_at_ms: NOW,
        my_review: None,
        ci_known: true,
        ci_at_ms: NOW,
        waiting: None,
        waiting_not_known: None,
        asked_at_ms: None,
        since: None,
        links: None,
        head_at_ms: head_ago.map(|d| NOW - d * DAY_MS),
        retention,
        review_known: true,
        opinions: None,
        size: None,
        mergeable: None,
        areas: None,
    };
    // Unread: a public repo may keep CI for only 1 day (NEX-104).
    let unread = Retention::default();
    let thirty = Retention { days: Some(30) };
    let expired = CiNow::Unknown(Why::MayHaveExpired);
    assert_eq!(view(Some(0), unread).ci(NOW), CiNow::Known(None));
    assert_eq!(view(Some(2), unread).ci(NOW), expired);
    assert_eq!(view(Some(10), unread).ci(NOW), expired);
    assert_eq!(view(Some(20), thirty).ci(NOW), CiNow::Known(None));
    assert_eq!(view(Some(31), thirty).ci(NOW), expired);
    assert_eq!(
        view(None, thirty).ci(NOW),
        expired,
        "an unknown date may be old"
    );
    // A state is a state, however old.
    let mut v = view(Some(400), unread);
    v.ci_state = Some(CiState::Failure);
    assert_eq!(v.ci(NOW), CiNow::Known(Some(CiState::Failure)));
}

/// A newer fetch replaces checks and threads as a whole: a thread that is
/// gone on the host is gone here; an older fetch never overwrites it.
#[tokio::test]
async fn a_pr_detail_is_replaced_as_a_whole_and_in_order() {
    let dir = Dir::new("detail-replace");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_pr_detail(
            100,
            detail(
                vec![check("run:1", "FAILURE")],
                vec![thread("T_1", false, &[5]), thread("T_2", false, &[6])],
            ),
        )
        .await
        .unwrap();
    let newer = detail(
        vec![check("run:1", "SUCCESS")],
        vec![thread("T_1", true, &[5, 7])],
    );
    cache.record_pr_detail(300, newer.clone()).await.unwrap();
    let got = stored(&cache).await;
    assert_eq!(
        (got.checks.clone(), got.threads.clone()),
        (newer.checks.clone(), newer.threads.clone())
    );

    // A fetch that started earlier but finished later changes nothing here.
    cache
        .record_pr_detail(200, detail(vec![check("run:1", "FAILURE")], vec![]))
        .await
        .unwrap();
    let got = stored(&cache).await;
    assert_eq!(
        (got.fetched_at_ms, got.checks, got.threads),
        (300, newer.checks, newer.threads)
    );
}

/// A detail that cannot be stored whole is not stored at all.
#[tokio::test]
async fn a_failed_detail_write_keeps_the_old_snapshot() {
    let dir = Dir::new("detail-fail");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let good = detail(
        vec![check("run:1", "SUCCESS")],
        vec![thread("T_1", false, &[5])],
    );
    cache.record_pr_detail(100, good.clone()).await.unwrap();
    // Two threads claim the same comment, or a thread comes twice.
    for (at, threads) in [
        (
            200,
            vec![thread("T_8", false, &[42]), thread("T_9", false, &[42])],
        ),
        (
            300,
            vec![thread("T_1", false, &[5]), thread("T_1", true, &[6])],
        ),
        (400, vec![thread("T_8", false, &[42, 42])]),
    ] {
        let bad = detail(vec![check("run:9", "FAILURE")], threads);
        let err = cache.record_pr_detail(at, bad).await.unwrap_err();
        assert!(err.to_string().contains("twice"), "{err}");
        let got = stored(&cache).await;
        assert_eq!(
            (got.fetched_at_ms, got.checks, got.threads),
            (100, good.checks.clone(), good.threads.clone())
        );
    }
}

/// The schema rejects rows the code must never write.
#[tokio::test]
async fn the_detail_schema_rejects_bad_rows() {
    let dir = Dir::new("detail-schema");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_pr_detail(100, detail(vec![], vec![thread("T_1", false, &[5])]))
        .await
        .unwrap();
    let path = cache.path().to_owned();
    drop(cache);
    let conn = Connection::open(&path).unwrap();
    let pk: i64 = conn
        .query_row("SELECT pk FROM pull_requests", [], |r| r.get(0))
        .unwrap();
    for sql in [
        format!("INSERT INTO pr_checks (pr_pk, check_key, kind, name) VALUES ({pk}, 'x', 'run', 'n')"),
        format!("INSERT INTO pr_checks (pr_pk, check_key, kind, name) VALUES ({pk}, 'run:1', 'other', 'n')"),
        format!("INSERT INTO review_threads (thread_node_id, pr_pk, path, is_resolved, is_outdated, comments_total) VALUES ('T_2', {pk}, 'p', 2, 0, 0)"),
        "INSERT INTO review_comments (comment_db_id, thread_node_id, author_is_bot, body, created_at_ms, diff_hunk) VALUES (0, 'T_1', 0, 'b', 1, '')".into(),
        "INSERT INTO review_comments (comment_db_id, thread_node_id, author_is_bot, body, created_at_ms, diff_hunk) VALUES (9, 'T_missing', 0, 'b', 1, '')".into(),
        // NEX-170: a head branch is never empty, and only with details.
        format!("UPDATE pull_requests SET head_ref = '' WHERE pk = {pk}"),
        format!("UPDATE pull_requests SET head_ref = 'main', detail_fetched_at_ms = NULL WHERE pk = {pk}"),
    ] {
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        assert!(conn.execute(&sql, []).is_err(), "accepted: {sql}");
    }
}

/// NEX-140: a section's last fetch is stored with whether it read every
/// page; the schema refuses a complete fetch that did not.
#[tokio::test]
async fn a_fetch_stores_whether_it_read_every_page() {
    let dir = Dir::new("read-all");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut f = fetch("s", 10, false, vec![pr(1, 1, "a", 5)]);
    f.read_all = true;
    cache.record_section_fetch(f).await.unwrap();
    let sync = cache.section("s".into(), 1).await.unwrap().sync.unwrap();
    assert_eq!((sync.complete, sync.read_all), (Some(false), Some(true)));
    cache
        .record_section_fetch(fetch("s", 20, false, vec![pr(1, 1, "a", 5)]))
        .await
        .unwrap();
    let sync = cache.section("s".into(), 1).await.unwrap().sync.unwrap();
    assert_eq!(sync.read_all, Some(false));
    let path = cache.path().to_owned();
    drop(cache);
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    let bad = "UPDATE sync_state SET last_complete = 1, last_read_all = 0";
    assert!(conn.execute(bad, []).is_err(), "accepted: {bad}");
    let bad = "UPDATE sync_state SET last_read_all = 2";
    assert!(conn.execute(bad, []).is_err(), "accepted: {bad}");
}

/// NEX-65: the chain and release tables reject rows the code must never
/// write: a moving tag with a place, two commits with one number, a
/// release state without its source.
#[tokio::test]
async fn the_release_schema_rejects_bad_rows() {
    let dir = Dir::new("release-schema");
    let path = Cache::open(&dir.0, &owner(1, "repo"))
        .unwrap()
        .path()
        .to_owned();
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    let a = "a".repeat(40);
    let b = "b".repeat(40);
    conn.execute_batch(&format!(
        "PRAGMA foreign_keys = ON;
         INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
           VALUES (7, 'R_7', 'o/r', 0, 1);
         INSERT INTO main_chain (repo_db_id, oid, seq) VALUES (7, '{a}', 1);
         INSERT INTO release_tags (repo_db_id, name, commit_oid, at_ms, prerelease, moving, base_seq)
           VALUES (7, 'v1', '{a}', 1, 0, 0, 1);
         INSERT INTO landed_sync (repo_db_id, last_attempt_ms) VALUES (7, 1);"
    ))
    .unwrap();
    for sql in [
        format!("INSERT INTO main_chain (repo_db_id, oid, seq) VALUES (7, '{b}', 1)"),
        format!("INSERT INTO main_chain (repo_db_id, oid, seq) VALUES (7, '{b}', 0)"),
        "INSERT INTO main_chain (repo_db_id, oid, seq) VALUES (7, 'short', 2)".into(),
        format!("INSERT INTO main_chain (repo_db_id, oid, seq) VALUES (8, '{b}', 2)"),
        format!(
            "INSERT INTO release_tags (repo_db_id, name, commit_oid, at_ms, prerelease, moving, base_seq)
             VALUES (7, 'nightly', '{b}', 1, 0, 1, 3)"
        ),
        format!(
            "INSERT INTO release_tags (repo_db_id, name, commit_oid, at_ms, prerelease, moving, base_seq)
             VALUES (7, 'v2', '{b}', 1, 0, 0, -1)"
        ),
        "UPDATE landed_sync SET tags_success_ms = 1, tags_attempt_ms = 1".into(),
        "UPDATE landed_sync SET tags_source = 'tags', tags_attempt_ms = 1, tags_success_ms = 2"
            .into(),
        "UPDATE landed_sync SET tags_source = 'maybe'".into(),
    ] {
        assert!(conn.execute(&sql, []).is_err(), "accepted: {sql}");
    }
}

/// Founder report 2026-11-06: a release stored before step 59 as holding
/// no chain commit is placed again; every other placement stays.
#[tokio::test]
async fn releases_placed_below_the_chain_are_placed_again_after_the_step() {
    let dir = Dir::new("release-replace-upgrade");
    let path = Cache::open(&dir.0, &owner(1, "repo"))
        .unwrap()
        .path()
        .to_owned();
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(UNDO_70).unwrap();
    conn.execute_batch(UNDO_69).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
           VALUES (7, 'R_7', 'o/r', 0, 1);
         INSERT INTO release_tags (repo_db_id, name, commit_oid, at_ms, prerelease, moving, base_seq)
           VALUES (7, 'v1', '{a}', 1, 0, 0, 0), (7, 'v2', '{a}', 2, 0, 0, 5),
                  (7, 'v3', '{a}', 3, 0, 0, NULL), (7, 'nightly', '{a}', 4, 0, 1, NULL);
         ALTER TABLE landed_commits DROP COLUMN rollup_missing_ms;
         ALTER TABLE landed_commits DROP COLUMN rollup_failed_push;
         ALTER TABLE landed_commits DROP COLUMN rollup_failed;
         ALTER TABLE landed_commits DROP COLUMN rollup_state;
         ALTER TABLE landed_commits DROP COLUMN rollup_read_ms;
         ALTER TABLE workflow_runs DROP COLUMN jobs;
         ALTER TABLE workflow_runs DROP COLUMN earlier_read;
         DROP TABLE config_repos_not_found;
         ALTER TABLE pr_detail_state DROP COLUMN ci_state;
         DROP INDEX pr_head_ref;
         ALTER TABLE events DROP COLUMN actor_kind;
         PRAGMA user_version = 58;",
        a = "a".repeat(40),
    ))
    .unwrap();
    drop(conn);
    drop(Cache::open(&dir.0, &owner(1, "repo")).unwrap());
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    let tags: Vec<(String, Option<i64>)> = conn
        .prepare("SELECT name, base_seq FROM release_tags ORDER BY name")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        tags,
        [
            ("nightly".into(), None),
            ("v1".into(), None),
            ("v2".into(), Some(5)),
            ("v3".into(), None),
        ]
    );
}

/// NEX-334: before step 63 a stacked PR's landing was stored as a direct
/// push (`none`). The step forgets that its event was mapped, so the next
/// sync maps it again and asks for its PR; a landing with a PR, or one
/// GitHub did not find, stays done.
#[tokio::test]
async fn landings_with_no_pr_are_mapped_again_after_the_step() {
    let dir = Dir::new("no-pr-landing-upgrade");
    let path = Cache::open(&dir.0, &owner(1, "repo"))
        .unwrap()
        .path()
        .to_owned();
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    let o = |c: char| c.to_string().repeat(40);
    conn.execute_batch(UNDO_70).unwrap();
    conn.execute_batch(UNDO_69).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
           VALUES (7, 'R_7', 'o/r', 0, 1);
         INSERT INTO events (event_key, repo_db_id, kind, git_ref, after_oid, occurred_at,
                             occurred_at_ms, fetched_at_ms, seq)
           VALUES ('activity:1', 7, 'push', 'refs/heads/main', '{a}', 't', 1, 1, 1),
                  ('activity:2', 7, 'push', 'refs/heads/main', '{b}', 't', 2, 2, 2),
                  ('activity:3', 7, 'push', 'refs/heads/main', '{c}', 't', 3, 3, 3);
         INSERT INTO landed_events (event_key, state)
           VALUES ('activity:1', 'done'), ('activity:2', 'done'), ('activity:3', 'done');
         INSERT INTO landed_commits (repo_db_id, oid, event_key, position, headline, pr_state,
                                     pr_number)
           VALUES (7, '{a}', 'activity:1', 0, 'top of a stack (#2872)', 'none', NULL),
                  (7, '{b}', 'activity:2', 0, 'a PR', 'pr', 2871),
                  (7, '{c}', 'activity:3', 0, 'not found', 'unknown', NULL);
         ALTER TABLE landed_commits DROP COLUMN rollup_missing_ms;
         ALTER TABLE landed_commits DROP COLUMN rollup_failed_push;
         ALTER TABLE landed_commits DROP COLUMN rollup_failed;
         ALTER TABLE landed_commits DROP COLUMN rollup_state;
         ALTER TABLE landed_commits DROP COLUMN rollup_read_ms;
         ALTER TABLE workflow_runs DROP COLUMN jobs;
         ALTER TABLE workflow_runs DROP COLUMN earlier_read;
         ALTER TABLE events DROP COLUMN actor_kind;
         PRAGMA user_version = 62;",
        a = o('a'),
        b = o('b'),
        c = o('c'),
    ))
    .unwrap();
    drop(conn);
    drop(Cache::open(&dir.0, &owner(1, "repo")).unwrap());
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    let states: Vec<String> = conn
        .prepare("SELECT event_key FROM landed_events ORDER BY event_key")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(states, ["activity:2", "activity:3"]);
    let rows: i64 = conn
        .query_row("SELECT count(*) FROM landed_commits", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 3, "the rows stay until the next sync maps them");
}

/// NEX-319: a push to a stacked branch read before step 67 has no PR,
/// and a push older than a day is not read again for it. After the step
/// the next sync reads it again, by its branch's PRs too. A push read
/// with its PR is not read again.
#[tokio::test]
async fn pushes_read_with_no_pr_are_read_again_after_the_step() {
    let dir = Dir::new("no-pr-push-upgrade");
    let path = Cache::open(&dir.0, &owner(1, "repo"))
        .unwrap()
        .path()
        .to_owned();
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    let o = |c: char| c.to_string().repeat(40);
    conn.execute_batch(UNDO_70).unwrap();
    conn.execute_batch(UNDO_69).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
           VALUES (7, 'R_7', 'o/r', 0, 1);
         INSERT INTO events (event_key, repo_db_id, kind, git_ref, after_oid, occurred_at,
                             occurred_at_ms, fetched_at_ms, seq)
           VALUES ('activity:1', 7, 'force_push', 'refs/heads/stack-2', '{a}', 't', 1, 1, 1),
                  ('activity:2', 7, 'push', 'refs/heads/feature', '{b}', 't', 2, 2, 2);
         INSERT INTO event_pr_reads (event_key, repo_db_id, read_at_ms)
           VALUES ('activity:1', 7, 3);
         INSERT INTO event_pr_reads (event_key, repo_db_id, read_at_ms, pr_number, head_oid)
           VALUES ('activity:2', 7, 3, 5, '{b}');
         ALTER TABLE events DROP COLUMN actor_kind;
         PRAGMA user_version = 66;",
        a = o('a'),
        b = o('b'),
    ))
    .unwrap();
    drop(conn);
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let week = 7 * 24 * 3_600_000;
    let (_, pushes) = cache.pushes_to_read(7, 0, week, 10).await.unwrap();
    assert_eq!(
        pushes,
        [crate::events::PushToRead {
            event_key: "activity:1".into(),
            oid: o('a'),
            branch: "stack-2".into(),
        }]
    );
}

/// NEX-376: an event stored before step 68 has no actor kind: after the
/// upgrade it reads as not known, never as a person, and keeps its other
/// facts. An event stored after it keeps the kind GitHub gave.
#[tokio::test]
async fn events_stored_before_the_step_have_no_actor_kind() {
    use ngt_proto::AuthorKind;
    let dir = Dir::new("actor-kind-upgrade");
    let path = Cache::open(&dir.0, &owner(1, "repo"))
        .unwrap()
        .path()
        .to_owned();
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(UNDO_70).unwrap();
    conn.execute_batch(UNDO_69).unwrap();
    conn.execute_batch(&format!(
        "ALTER TABLE events DROP COLUMN actor_kind;
         INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
           VALUES (1, 'R_1', 'o/r', 0, 1);
         INSERT INTO events (event_key, repo_db_id, kind, git_ref, after_oid, actor_login,
                             actor_db_id, occurred_at, occurred_at_ms, fetched_at_ms, seq)
           VALUES ('activity:1', 1, 'push', 'refs/heads/main', '{a}', 'dependabot[bot]',
                   49699333, 't', 1, 1, 1);
         UPDATE meta SET value = '1' WHERE key = 'event_seq';
         PRAGMA user_version = 67;",
        a = "a".repeat(40),
    ))
    .unwrap();
    drop(conn);
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut new = events::ev(2, 2);
    new.actor_login = Some("dependabot[bot]".into());
    new.actor_kind = AuthorKind::Bot;
    cache
        .record_repo_events(events::run(vec![new], "E", None), 3, 3)
        .await
        .unwrap();
    let page = cache
        .event_page(crate::events::Filter::default(), None, None, vec![1], 50)
        .await
        .unwrap();
    let kinds: Vec<_> = page
        .rows
        .iter()
        .map(|r| {
            (
                r.event.key.as_str(),
                r.event.actor_login.as_deref(),
                r.event.actor_kind,
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("activity:1", Some("dependabot[bot]"), AuthorKind::Unknown),
            ("activity:2", Some("dependabot[bot]"), AuthorKind::Bot),
        ]
    );
}

/// NEX-356: names of a failure stored before step 66 lack the failed
/// push workflows. The next sync reads them again, once; the names
/// stored stay until then.
#[tokio::test]
async fn failed_checks_are_read_again_after_the_step() {
    let dir = Dir::new("failed-push-upgrade");
    let path = Cache::open(&dir.0, &owner(1, "repo"))
        .unwrap()
        .path()
        .to_owned();
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    let o = |c: char| c.to_string().repeat(40);
    let now: i64 = 1_790_000_000_000;
    conn.execute_batch(UNDO_70).unwrap();
    conn.execute_batch(UNDO_69).unwrap();
    conn.execute_batch(&format!(
        "ALTER TABLE landed_commits DROP COLUMN rollup_missing_ms;
         ALTER TABLE landed_commits DROP COLUMN rollup_failed_push;
         ALTER TABLE events DROP COLUMN actor_kind;
         PRAGMA user_version = 65;
         INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
           VALUES (7, 'R_7', 'o/r', 0, 1);
         INSERT INTO events (event_key, repo_db_id, kind, git_ref, after_oid, occurred_at,
                             occurred_at_ms, fetched_at_ms, seq)
           VALUES ('activity:1', 7, 'push', 'refs/heads/main', '{a}', 't', {now}, {now}, 1),
                  ('activity:2', 7, 'push', 'refs/heads/main', '{b}', 't', {now}, {now}, 2);
         INSERT INTO landed_events (event_key, state)
           VALUES ('activity:1', 'done'), ('activity:2', 'done');
         INSERT INTO landed_commits (repo_db_id, oid, event_key, position, headline, pr_state,
                                     rollup_read_ms, rollup_state, rollup_failed)
           VALUES (7, '{a}', 'activity:1', 0, 'red', 'none', {now}, 'FAILURE',
                   '[{{\"name\":\"buildkite/bun\",\"failed\":1}}]'),
                  (7, '{b}', 'activity:2', 0, 'green', 'none', {now}, 'SUCCESS', NULL);",
        a = o('a'),
        b = o('b'),
    ))
    .unwrap();
    drop(conn);
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let w = cache.landed_work(7, now - 1, now + 1).await.unwrap();
    assert_eq!(w.checks_due, [o('a')]);
    drop(cache);
    wait_until_closed(&path);
    let kept: (Option<String>, Option<String>) = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT rollup_failed, rollup_failed_push FROM landed_commits WHERE oid = ?1",
            [o('a')],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        kept,
        (
            Some(r#"[{"name":"buildkite/bun","failed":1}]"#.into()),
            None
        )
    );
}

/// NEX-175: the chain read below goes under the stored chain's lowest
/// row. When numbers would reach 0, every row and placed tag moves up
/// first; a tag placed below the chain is placed again. A read that began
/// at another lowest row adds nothing. The frontier is always a chain
/// commit: the schema refuses another, and it goes with its row.
#[tokio::test]
async fn a_chain_read_below_goes_under_the_lowest_row() {
    use crate::landed::{ChainBelow, Frontier, RepoLanded};
    let dir = Dir::new("chain-below");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let path = cache.path().to_owned();
    let o = |c: char| c.to_string().repeat(40);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(&format!(
        "PRAGMA foreign_keys = ON;
         INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
           VALUES (7, 'R_7', 'o/r', 0, 1), (8, 'R_8', 'o/s', 0, 1);
         INSERT INTO main_chain (repo_db_id, oid, seq)
           VALUES (7, '{c}', 3), (7, '{b}', 2), (7, '{a}', 1);
         INSERT INTO release_tags (repo_db_id, name, commit_oid, at_ms, prerelease, moving, base_seq)
           VALUES (7, 'v1', '{b}', 1, 0, 0, 2), (7, 'v0', '{d}', 1, 0, 0, 0);
         INSERT INTO landed_sync (repo_db_id, last_attempt_ms) VALUES (7, 1);",
        a = o('a'),
        b = o('b'),
        c = o('c'),
        d = o('d'),
    ))
    .unwrap();
    let below = |bottom: char, rows: &[char], frontier: Frontier| RepoLanded {
        repo_db_id: 7,
        branch: Some("main".into()),
        commits: vec![],
        events: vec![],
        runs: vec![],
        push: None,
        queue: None,
        runs_full: false,
        chain: None,
        releases: None,
        frontier,
        chain_below: Some(ChainBelow {
            bottom: o(bottom),
            rows: rows.iter().map(|c| o(*c)).collect(),
        }),
        sizes: Vec::new(),
        closes: Default::default(),
        run_facts: Default::default(),
        rollups: Default::default(),
    };
    let state = || {
        let chain: Vec<(char, i64)> = conn
            .prepare("SELECT oid, seq FROM main_chain WHERE repo_db_id = 7 ORDER BY seq DESC")
            .unwrap()
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.map(|(o, s)| (o.chars().next().unwrap(), s)).unwrap())
            .collect();
        let tags: Vec<(String, Option<i64>)> = conn
            .prepare("SELECT name, base_seq FROM release_tags WHERE repo_db_id = 7 ORDER BY name")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let frontier: Option<String> = conn
            .query_row(
                "SELECT frontier_oid FROM landed_sync WHERE repo_db_id = 7",
                [],
                |r| r.get(0),
            )
            .unwrap();
        (chain, tags, frontier.map(|f| f.chars().next().unwrap()))
    };
    cache
        .record_landed(below('a', &['9', '8'], Frontier::Set(o('8'))), 2, 2)
        .await
        .unwrap();
    let moved = (
        vec![('c', 8), ('b', 7), ('a', 6), ('9', 5), ('8', 4)],
        vec![("v0".to_owned(), None), ("v1".to_owned(), Some(7))],
        Some('8'),
    );
    assert_eq!(state(), moved);
    // `a` is no longer the lowest row; `7` is not a chain commit.
    cache
        .record_landed(below('a', &['7'], Frontier::Set(o('7'))), 3, 3)
        .await
        .unwrap();
    assert_eq!(state(), moved);
    for sql in [
        format!("UPDATE landed_sync SET frontier_oid = '{}'", o('7')),
        "UPDATE landed_sync SET frontier_oid = 'short'".into(),
        format!(
            "INSERT INTO landed_sync (repo_db_id, last_attempt_ms, frontier_oid)
             VALUES (8, 1, '{}')",
            o('c')
        ),
    ] {
        assert!(conn.execute(&sql, []).is_err(), "accepted: {sql}");
    }
    conn.execute("DELETE FROM main_chain WHERE seq = 4", [])
        .unwrap();
    assert_eq!(state().2, None, "it went with its row");
}

/// NEX-175: a cache from before step 39 holds unreached events with no
/// frontier, which no sync would read again. The upgrade forgets that
/// they were not reached, so the next sync maps them again; done events
/// stay done.
#[tokio::test]
async fn unreached_events_are_mapped_again_after_the_upgrade() {
    let dir = Dir::new("unreached-upgrade");
    let path = Cache::open(&dir.0, &owner(1, "repo"))
        .unwrap()
        .path()
        .to_owned();
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(UNDO_58).unwrap();
    conn.execute_batch(UNDO_57).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
           VALUES (7, 'R_7', 'o/r', 0, 1);
         INSERT INTO events (event_key, repo_db_id, kind, git_ref, after_oid, occurred_at,
                             occurred_at_ms, fetched_at_ms, seq)
           VALUES ('activity:1', 7, 'push', 'refs/heads/main', '{a}', 't', 1, 1, 1),
                  ('activity:2', 7, 'push', 'refs/heads/main', '{a}', 't', 2, 2, 2);
         INSERT INTO landed_events (event_key, state)
           VALUES ('activity:1', 'unreached'), ('activity:2', 'done');
         DROP TABLE version_compare_files; DROP TABLE version_compares;
         DROP TABLE pr_version_reviews; DROP TABLE pr_timeline_events;
         DROP TABLE pr_version_reads;
         DROP TABLE commit_files; DROP TABLE commit_file_lists;
         DROP TABLE pr_commit_list_commits; DROP TABLE pr_commit_lists;
         ALTER TABLE review_threads DROP COLUMN commit_oid;
         ALTER TABLE review_threads DROP COLUMN commit_known;
         ALTER TABLE review_threads DROP COLUMN viewer_can_unresolve;
         ALTER TABLE pull_requests DROP COLUMN head_ref;
         DROP TRIGGER main_chain_frontier_goes; DROP TRIGGER landed_frontier_stays_on_chain;
         DROP TRIGGER landed_frontier_on_chain; ALTER TABLE landed_sync DROP COLUMN frontier_oid;
         PRAGMA user_version = 38;",
        a = "a".repeat(40)
    ))
    .unwrap();
    drop(conn);
    drop(Cache::open(&dir.0, &owner(1, "repo")).unwrap());
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    let states: Vec<(String, String)> = conn
        .prepare("SELECT event_key, state FROM landed_events ORDER BY event_key")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(states, [("activity:2".to_owned(), "done".to_owned())]);
    let events: i64 = conn
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(events, 2, "the events stay");
}

/// Founder report 2026-11-05: a landed row stored before step 56 has no
/// size read. After the upgrade the next landed sync asks for its PR's
/// size; a direct push has none to ask for.
#[tokio::test]
async fn landed_rows_from_before_the_step_are_sized_again() {
    let dir = Dir::new("landed-size-upgrade");
    let path = Cache::open(&dir.0, &owner(1, "repo"))
        .unwrap()
        .path()
        .to_owned();
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(UNDO_58).unwrap();
    conn.execute_batch(&format!(
        "DROP TABLE event_pr_reads;
         ALTER TABLE landed_commits DROP COLUMN pr_changed_files;
         ALTER TABLE landed_commits DROP COLUMN pr_deletions;
         ALTER TABLE landed_commits DROP COLUMN pr_additions;
         ALTER TABLE landed_commits DROP COLUMN pr_size_at_ms;
         INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
           VALUES (7, 'R_7', 'o/r', 0, 1);
         INSERT INTO events (event_key, repo_db_id, kind, git_ref, after_oid, occurred_at,
                             occurred_at_ms, fetched_at_ms, seq)
           VALUES ('activity:1', 7, 'pr_merge', 'refs/heads/main', '{a}', 't', 1, 1, 1),
                  ('activity:2', 7, 'push', 'refs/heads/main', '{b}', 't', 2, 2, 2);
         INSERT INTO landed_commits (repo_db_id, oid, event_key, position, headline,
                                     pr_state, pr_number)
           VALUES (7, '{a}', 'activity:1', 0, 'Merge', 'pr', 42),
                  (7, '{b}', 'activity:2', 0, 'Push', 'none', NULL);
         PRAGMA user_version = 55;",
        a = "a".repeat(40),
        b = "b".repeat(40)
    ))
    .unwrap();
    drop(conn);
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    assert_eq!(cache.landed_work(7, 0, 0).await.unwrap().no_size, [42]);
}

/// Founder report 2026-11-06: a push stored before step 57 has no PR
/// read. After the upgrade the next events sync asks for it. The schema
/// refuses a read in another repo than its event.
#[tokio::test]
async fn pushes_from_before_the_step_are_read_after_the_upgrade() {
    let dir = Dir::new("push-pr-upgrade");
    let path = Cache::open(&dir.0, &owner(1, "repo"))
        .unwrap()
        .path()
        .to_owned();
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(UNDO_58).unwrap();
    conn.execute_batch(&format!(
        "DROP TABLE event_pr_reads;
         INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
           VALUES (7, 'R_7', 'o/r', 0, 1), (8, 'R_8', 'o/s', 0, 1);
         INSERT INTO events (event_key, repo_db_id, kind, git_ref, after_oid, occurred_at,
                             occurred_at_ms, fetched_at_ms, seq)
           VALUES ('activity:1', 7, 'push', 'refs/heads/feature', '{a}', 't', 1, 1, 1);
         PRAGMA user_version = 56;",
        a = "a".repeat(40),
    ))
    .unwrap();
    drop(conn);
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let (node, pushes) = cache.pushes_to_read(7, 0, 2, 10).await.unwrap();
    assert_eq!(node, "R_7");
    assert_eq!(
        pushes,
        [crate::events::PushToRead {
            event_key: "activity:1".into(),
            oid: "a".repeat(40),
            branch: "feature".into(),
        }]
    );
    drop(cache);
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    let insert = |repo: i64| {
        conn.execute(
            "INSERT INTO event_pr_reads (event_key, repo_db_id, read_at_ms) VALUES ('activity:1', ?1, 2)",
            [repo],
        )
    };
    assert!(insert(8).is_err(), "a read in another repo");
    let head = |oid: &str| {
        conn.execute(
            "INSERT INTO event_pr_reads (event_key, repo_db_id, read_at_ms, pr_number, head_oid)
             VALUES ('activity:1', 7, 2, 5, ?1)",
            [oid],
        )
    };
    assert!(
        head(&"A".repeat(40)).is_err(),
        "a head that is not lower hex"
    );
    assert!(insert(7).is_ok());
}

/// NEX-59: a failed sync of a section changes its members and PR rows in
/// no way; only the attempt and the error are new.
#[tokio::test]
async fn a_failed_section_sync_keeps_its_members_and_rows() {
    let dir = Dir::new("section-failure");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch(
            "s",
            100,
            true,
            vec![pr(1, 1, "a", 10), pr(1, 2, "b", 20)],
        ))
        .await
        .unwrap();
    let before = cache.section("s".into(), 10).await.unwrap();
    let err = crate::Error::Host {
        host: "github.com".into(),
        message: "HTTP 502".into(),
    };
    cache
        .record_section_failure("s".into(), 200, &err, None)
        .await
        .unwrap();
    let after = cache.section("s".into(), 10).await.unwrap();
    assert_eq!(after.prs, before.prs, "members and rows unchanged");
    let sync = after.sync.unwrap();
    assert_eq!(
        (sync.last_synced_at_ms, sync.last_attempt_at_ms),
        (Some(100), 200)
    );
    assert_eq!(sync.last_error.unwrap().code, "host");
}

/// A cache from before step 3 upgrades in place and keeps its rows.
/// NEX-312: a stored "not found" whose name finds a stored repo now (a
/// section sync read it, or GitHub made it visible) says nothing: the
/// read leaves it out, though no world sync looked again yet.
#[tokio::test]
async fn a_config_repo_not_found_that_is_stored_now_reads_as_found() {
    let dir = Dir::new("config-not-found-stored-now");
    let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let config = vec!["Org/Gone".to_owned(), "org/still".to_owned()];
    c.record_config_lookups(
        config,
        vec![],
        vec![("Org/Gone".into(), 5), ("org/still".into(), 5)],
    )
    .await
    .unwrap();
    c.record_repo(
        RepoRecord {
            db_id: 9,
            node_id: "R_9".into(),
            full_name: "org/gone".into(),
            is_private: true,
        },
        6,
    )
    .await
    .unwrap();
    assert_eq!(
        c.config_not_found().await.unwrap(),
        [("org/still".to_owned(), 5)]
    );
}

#[tokio::test]
async fn a_step_two_cache_upgrades_and_keeps_its_data() {
    let dir = Dir::new("detail-migrate");
    let path = {
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let row = with_shape(
            with_ci(pr(1, 1, "legacy_title", 10), Some(CiState::Success), None),
            Some(Some(SIZE)),
            Some(Some(Mergeable::Conflicting)),
        );
        c.record_section_fetch(fetch("s", 100, true, vec![row]))
            .await
            .unwrap();
        c.path().to_owned()
    };
    wait_until_closed(&path);
    // Undo steps 58 to 3, as a cache from an older release would be.
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(UNDO_58).unwrap();
    conn.execute_batch(UNDO_57).unwrap();
    conn.execute_batch(
        "DROP TABLE version_compare_files; DROP TABLE version_compares;
         DROP TABLE pr_version_reviews; DROP TABLE pr_timeline_events;
         DROP TABLE pr_version_reads;
         DROP TABLE commit_files; DROP TABLE commit_file_lists;
         DROP TABLE pr_commit_list_commits; DROP TABLE pr_commit_lists;
         ALTER TABLE review_threads DROP COLUMN commit_oid;
         ALTER TABLE review_threads DROP COLUMN commit_known;
         ALTER TABLE review_threads DROP COLUMN viewer_can_unresolve;
         ALTER TABLE pull_requests DROP COLUMN head_ref;
         DROP TRIGGER main_chain_frontier_goes; DROP TRIGGER landed_frontier_stays_on_chain;
         DROP TRIGGER landed_frontier_on_chain; ALTER TABLE landed_sync DROP COLUMN frontier_oid;
         DROP INDEX pr_head; DROP INDEX pr_commits_oid;
         ALTER TABLE workflow_runs DROP COLUMN failed_attempt;
         ALTER TABLE workflow_runs DROP COLUMN updated_at_ms;
         ALTER TABLE workflow_runs DROP COLUMN started_at_ms;
         ALTER TABLE landed_commits DROP COLUMN pr_author;
         ALTER TABLE landed_commits DROP COLUMN pr_title;
         ALTER TABLE sync_state DROP COLUMN files_error;
         DROP TABLE pr_file_list_files; DROP TABLE pr_file_lists;
         ALTER TABLE event_sync DROP COLUMN older_cursor;
         ALTER TABLE pr_detail_state DROP COLUMN conversation_json;
         ALTER TABLE review_comments DROP COLUMN minimized_reason;
         ALTER TABLE review_comments DROP COLUMN is_minimized;
         DROP TABLE pr_viewed_files; DROP TABLE pr_viewed;
         ALTER TABLE pull_requests DROP COLUMN mergeable_at_ms;
         ALTER TABLE pull_requests DROP COLUMN mergeable_head;
         ALTER TABLE pull_requests DROP COLUMN mergeable;
         ALTER TABLE pull_requests DROP COLUMN size_at_ms;
         ALTER TABLE pull_requests DROP COLUMN size_head;
         ALTER TABLE pull_requests DROP COLUMN changed_files;
         ALTER TABLE pull_requests DROP COLUMN deletions;
         ALTER TABLE pull_requests DROP COLUMN additions;
         ALTER TABLE pr_detail_state DROP COLUMN opinions_json;
         ALTER TABLE pull_requests DROP COLUMN changes_requested;
         ALTER TABLE pull_requests DROP COLUMN approvals;
         ALTER TABLE sync_state DROP COLUMN last_read_all;
         ALTER TABLE pull_requests DROP COLUMN read_by_viewer_at_ms;
         ALTER TABLE pull_requests DROP COLUMN read_by_viewer;
         ALTER TABLE pr_detail_state DROP COLUMN stack_json;
         ALTER TABLE pull_requests DROP COLUMN stack_base;
         ALTER TABLE pull_requests DROP COLUMN stack_position;
         ALTER TABLE pull_requests DROP COLUMN stack_size;
         ALTER TABLE pull_requests DROP COLUMN stack_number;
         ALTER TABLE pull_requests DROP COLUMN stack_known;
         ALTER TABLE review_comments DROP COLUMN author_association;
         ALTER TABLE review_comments DROP COLUMN state;
         ALTER TABLE review_threads DROP COLUMN viewer_can_resolve;
         DROP TABLE pr_commit_fts; DROP TABLE pr_commit_trigram; DROP TABLE pr_commits;
         DROP TABLE comment_fts; DROP TABLE comment_trigram;
         DROP TABLE landed_fts; DROP TABLE landed_trigram;
         DROP TRIGGER comment_ai; DROP TRIGGER comment_ad; DROP TRIGGER comment_au;
         DROP TRIGGER landed_ai; DROP TRIGGER landed_ad; DROP TRIGGER landed_au;
         DROP TRIGGER pr_ai; DROP TRIGGER pr_ad; DROP TRIGGER pr_au;
         DROP TABLE pr_trigram; DROP TABLE pr_fts;
         CREATE VIRTUAL TABLE pr_fts USING fts5 (title, body,
           content = 'pull_requests', content_rowid = 'pk',
           tokenize = \"unicode61 remove_diacritics 2 tokenchars '-_'\", prefix = '2 3');
         INSERT INTO pr_fts (pr_fts) VALUES ('rebuild');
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
         ALTER TABLE pr_detail_state DROP COLUMN pr_updated_at_ms;
         ALTER TABLE sync_state DROP COLUMN waiting_error;
         INSERT INTO pr_fts (pr_fts, rank) VALUES ('secure-delete', 0);
         ALTER TABLE sync_state DROP COLUMN last_synced_end_ms;
         ALTER TABLE landed_sync DROP COLUMN runs_full_ms;
         ALTER TABLE pr_detail_state DROP COLUMN merge_json;
         ALTER TABLE pull_requests DROP COLUMN waiting_at_ms;
         ALTER TABLE pull_requests DROP COLUMN waiting_rollup;
         ALTER TABLE pull_requests DROP COLUMN waiting_count;
         ALTER TABLE pull_requests DROP COLUMN waiting_head;
         ALTER TABLE pr_detail_state DROP COLUMN events_known;
         ALTER TABLE pr_checks DROP COLUMN event;
         ALTER TABLE pull_requests DROP COLUMN review_known;
         ALTER TABLE repos DROP COLUMN ci_retention_checked_ms;
         ALTER TABLE repos DROP COLUMN ci_retention_days;
         ALTER TABLE pr_detail_state DROP COLUMN checks_at_ms;
         ALTER TABLE pull_requests DROP COLUMN head_at_ms;
         ALTER TABLE pull_requests DROP COLUMN ci_at_ms;
         ALTER TABLE pull_requests DROP COLUMN ci_known;
         ALTER TABLE sync_state DROP COLUMN hidden_hint;
         ALTER TABLE sync_state DROP COLUMN hidden_why;
         ALTER TABLE sync_state DROP COLUMN hidden_count;
         DROP INDEX landed_reverts;
         ALTER TABLE landed_commits DROP COLUMN reverts_oid;
         ALTER TABLE landed_commits DROP COLUMN reverts_known;
         DROP TABLE blobs; DROP INDEX pr_diff_files_blob;
         ALTER TABLE pr_diff_files DROP COLUMN blob_oid;
         ALTER TABLE pr_diffs DROP COLUMN blob_oids_known;
         ALTER TABLE pr_detail_state DROP COLUMN merge_oid;
         ALTER TABLE pr_detail_state DROP COLUMN merge_known;
         DROP TABLE main_chain; DROP TABLE release_tags;
         ALTER TABLE landed_sync DROP COLUMN tags_error;
         ALTER TABLE landed_sync DROP COLUMN tags_success_ms;
         ALTER TABLE landed_sync DROP COLUMN tags_attempt_ms;
         ALTER TABLE landed_sync DROP COLUMN tags_complete_from_ms;
         ALTER TABLE landed_sync DROP COLUMN tags_source;
         DROP TRIGGER pr_head_is_an_oid; DROP TRIGGER pr_head_stays_an_oid;
         DROP TRIGGER sync_success_after_attempt; DROP TRIGGER sync_success_stays_after_attempt;
         ALTER TABLE pr_detail_state DROP COLUMN head_oid;
         DROP TRIGGER events_seq_required; DROP INDEX events_seq;
         ALTER TABLE events DROP COLUMN seq;
         DELETE FROM meta WHERE key IN ('event_seq', 'cache_id');
         DROP TABLE workflow_runs; DROP TABLE landed_commits; DROP TABLE landed_events;
         DROP TABLE landed_sync;
         DROP TABLE world; ALTER TABLE pull_requests DROP COLUMN base_ref;
         DROP TABLE event_sync; DROP TABLE events;
         DROP TABLE pr_diff_files; DROP TABLE pr_diffs;
         DROP TABLE review_changes;
         ALTER TABLE pull_requests DROP COLUMN my_review_at_ms;
         ALTER TABLE pull_requests DROP COLUMN my_review_oid;
         ALTER TABLE pull_requests DROP COLUMN my_review_known;
         DROP TABLE review_comments; DROP TABLE review_threads; DROP TABLE pr_checks;
         DROP TABLE pr_detail_state; PRAGMA user_version = 2;",
    )
    .unwrap();
    // Fresh statistics of a file far larger: only the migration makes
    // them due (NEX-216). A new step's index has none yet.
    conn.execute_batch(&format!(
        "UPDATE meta SET value = '{}' WHERE key = 'optimized_at_ms';
         UPDATE meta SET value = '999999999' WHERE key = 'optimized_pages';",
        crate::time::now_ms()
    ))
    .unwrap();
    drop(conn);
    let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let pages: String = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT value FROM meta WHERE key = 'optimized_pages'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(pages, "999999999", "the migration took statistics again");
    assert_eq!(keys(&c, "s").await, vec![(1, 1)]);
    // NEX-237: every step from 3 on ran: a row with an account keeps who
    // wrote it (step 45), here a user.
    let old = summary(&c, 1, 1).await;
    assert_eq!(old.author_kind, ngt_proto::AuthorKind::User);
    // NEX-38: an old row does not know the viewer's review: unknown, not
    // "never reviewed".
    let d = old.details.expect("details kept");
    assert_eq!(d.ci_state, Some(CiState::Success));
    assert_eq!(d.my_review, None);
    // NEX-39: nor its stack: unknown, not "not in a stack".
    assert_eq!(d.stack, None);
    // NEX-119: nor whether it was read.
    assert_eq!(d.read_by_viewer, None);
    // NEX-151: nor what reviewers said, so a `null` decision is unknown,
    // not "no review required".
    assert_eq!(d.opinions, None);
    assert_eq!(d.review_now(), crate::review::ReviewNow::Unknown);
    // NEX-160: nor its size or conflicts.
    assert_eq!((d.size, d.mergeable), (None, None));
    // NEX-140: nor whether its section's last fetch read every page.
    let sync = c.section("s".into(), 1).await.unwrap().sync.unwrap();
    assert_eq!((sync.complete, sync.read_all), (Some(true), None));
    // NEX-32: both search indexes hold the old row after the upgrade.
    let hits = |q: &'static str| {
        let c = c.clone();
        async move { c.search(q.into(), 10).await.unwrap().total }
    };
    assert_eq!((hits("legacy").await, hits("egac").await), (1, 1));
    let mut renamed = pr(1, 1, "renamed_widget", 20);
    renamed.details = None;
    c.record_section_fetch(fetch("s", 150, true, vec![renamed]))
        .await
        .unwrap();
    assert_eq!((hits("widget").await, hits("dget").await), (1, 1));
    c.record_pr_detail(200, detail(vec![check("run:1", "SUCCESS")], vec![]))
        .await
        .unwrap();
    assert_eq!(stored(&c).await.checks.len(), 1);
}

/// NEX-237: step 45 keeps who wrote each stored row. Every query that
/// stored one asked GitHub's `__typename`, and only `Bot` set the old
/// flag: a row with an account becomes a user or a bot, one with no
/// account unknown. Stored reviews and comments keep their kinds. Bot
/// counts were never stored: not known until the next read.
#[tokio::test]
async fn step_45_keeps_who_wrote_each_row() {
    use crate::review::{Bots, Opinions};
    use ngt_proto::AuthorKind::{Bot, Unknown, User};
    let dir = Dir::new("kinds-upgrade");
    let path = {
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let mut bot = pr(1, 2, "bump", 10);
        bot.author_login = Some("dependabot".into());
        bot.author_kind = Bot;
        let mut none = pr(1, 3, "old", 10);
        none.author_login = None;
        none.author_kind = Unknown;
        c.record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10), bot, none]))
            .await
            .unwrap();
        let mut d = detail(vec![], vec![thread("T_1", false, &[1, 2])]);
        d.threads[0].comments[1].author_login = Some("coderabbitai".into());
        d.threads[0].comments[1].author_kind = Bot;
        d.reviews.push(ReviewRecord {
            author_login: Some("copilot-pull-request-reviewer".into()),
            author_kind: Bot,
            state: "APPROVED".into(),
            submitted_at_ms: Some(40),
            body: Some(String::new()),
        });
        d.opinions = Some(Opinionated {
            reviews: d.reviews.clone(),
            total: 2,
        });
        let said = |login: Option<&str>, kind| ConversationComment {
            db_id: if login.is_some() { 9 } else { 10 },
            author_login: login.map(str::to_owned),
            author_kind: kind,
            body: "x".into(),
            created_at_ms: 5,
            minimized: false,
            minimized_reason: None,
        };
        d.conversation = Some(Conversation {
            comments: vec![said(Some("cli-triage"), Bot), said(None, Unknown)],
            total: 2,
            reviews: None,
        });
        d.pr = with_ci(pr(1, 1, "a", 10), None, None);
        d.pr.details.as_mut().unwrap().opinions = Some(Some(Opinions {
            approved: 1,
            changes_requested: 1,
            bots: Some(Bots {
                approved: 1,
                changes_requested: 0,
            }),
        }));
        c.record_pr_detail(200, d).await.unwrap();
        let o = summary(&c, 1, 1).await.details.unwrap().opinions.unwrap();
        assert!(o.only_bots_approved(), "stored as read");
        c.path().to_owned()
    };
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(UNDO_58).unwrap();
    conn.execute_batch(UNDO_57).unwrap();
    let flags: Vec<(i64, bool)> = conn
        .prepare("SELECT number, author_is_bot FROM pull_requests ORDER BY number")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(flags, [(1, false), (2, true), (3, false)], "the old shape");
    drop(conn);
    let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut kinds = Vec::new();
    for n in 1..=3 {
        kinds.push(summary(&c, 1, n).await.author_kind);
    }
    assert_eq!(kinds, [User, Bot, Unknown]);
    let d = stored(&c).await;
    let of = |r: &[ReviewRecord]| r.iter().map(|r| r.author_kind).collect::<Vec<_>>();
    assert_eq!(of(&d.reviews), [User, Bot]);
    assert_eq!(of(&d.opinions.as_ref().unwrap().reviews), [User, Bot]);
    let comments: Vec<_> = d.threads[0]
        .comments
        .iter()
        .map(|c| c.author_kind)
        .collect();
    assert_eq!(comments, [User, Bot]);
    let said = d.conversation.as_ref().unwrap().comments.iter();
    let said: Vec<_> = said.map(|c| c.author_kind).collect();
    assert_eq!(said, [Bot, Unknown]);
    let o = summary(&c, 1, 1).await.details.unwrap().opinions.unwrap();
    assert_eq!((o.approved, o.changes_requested, o.bots), (1, 1, None));
    assert!(!o.only_bots_approved(), "not known until the next read");
}

mod since_review {
    use super::*;
    use crate::review::{FileChange, FileChangeKind, ReviewedAt, SinceReview};

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const C: &str = "cccccccccccccccccccccccccccccccccccccccc";

    /// NEX-53: a fetch that did not ask for the viewer's review (or the
    /// base) keeps what is stored: not asked is not "never reviewed".
    #[tokio::test]
    async fn a_fetch_that_did_not_ask_keeps_the_review() {
        let dir = Dir::new("review-not-asked");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let store = |p: PrRecord, at: i64| fetch("s", at, true, vec![p]);
        let mut first = reviewed_on(B, Some(Some(A)));
        first.details.as_mut().unwrap().base_ref = Some("main".into());
        cache.record_section_fetch(store(first, 100)).await.unwrap();
        cache
            .record_section_fetch(store(reviewed_on(C, None), 200))
            .await
            .unwrap();
        let d = summary(&cache, 1, 1).await.details.unwrap();
        assert_eq!(
            d.head_sha.as_deref(),
            Some(C),
            "the fetch's own fields apply"
        );
        assert_eq!(
            d.my_review.flatten().map(|r| r.commit_oid).as_deref(),
            Some(A)
        );
        assert_eq!(d.base_ref.as_deref(), Some("main"));
    }

    /// NEX-170: the head branch name is stored; a fetch that did not ask
    /// for it keeps it; a later fetch that read it replaces it, an older
    /// one does not.
    #[tokio::test]
    async fn a_head_branch_is_kept_until_a_newer_fetch_reads_it() {
        let dir = Dir::new("head-ref");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let store = |head: Option<&str>, at: i64| {
            let mut p = reviewed_on(B, None);
            p.details.as_mut().unwrap().head_ref = head.map(str::to_owned);
            fetch("s", at, true, vec![p])
        };
        let head = |cache: &Cache| {
            let cache = cache.clone();
            async move { summary(&cache, 1, 1).await.details.unwrap().head_ref }
        };
        cache
            .record_section_fetch(store(Some("feat/x"), 100))
            .await
            .unwrap();
        assert_eq!(head(&cache).await.as_deref(), Some("feat/x"));
        cache.record_section_fetch(store(None, 200)).await.unwrap();
        assert_eq!(head(&cache).await.as_deref(), Some("feat/x"), "not asked");
        cache
            .record_section_fetch(store(Some("feat/y"), 300))
            .await
            .unwrap();
        assert_eq!(head(&cache).await.as_deref(), Some("feat/y"));
        cache
            .record_section_fetch(store(Some("old"), 250))
            .await
            .unwrap();
        assert_eq!(head(&cache).await.as_deref(), Some("feat/y"), "older fetch");
    }

    /// NEX-112: after the clock steps back, a newer result for the same
    /// pair of commits still replaces the stored one (the NEX-91 rule).
    #[tokio::test]
    async fn after_a_clock_step_a_newer_result_replaces_the_stored_one() {
        const HOUR: i64 = 3_600_000;
        let t = 10 * HOUR;
        let dir = Dir::new("review-clock-step");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", t, true, vec![reviewed_on(B, Some(Some(A)))]))
            .await
            .unwrap();
        cache
            .record_since_review(id(1, 1), t, changes(B))
            .await
            .unwrap();
        let mut newer = changes(B);
        newer.force_pushes = 1;
        cache
            .record_since_review(id(1, 1), t - HOUR, newer.clone())
            .await
            .unwrap();
        let shown = cache.get_pr(id(1, 1)).await.unwrap().unwrap().since_review;
        assert_eq!(shown, Some(newer));
    }

    fn reviewed_on(head: &str, mine: Option<Option<&str>>) -> PrRecord {
        let mut p = pr(1, 1, "a", 10);
        p.details = Some(PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: mine.map(|m| {
                m.map(|oid| ReviewedAt {
                    commit_oid: oid.into(),
                    submitted_at_ms: 500,
                })
            }),
            review_decision: None,
            ci_state: None,
            head_sha: Some(head.into()),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: None,
            size: None,
            mergeable: None,
        });
        p
    }

    fn changes(head: &str) -> SinceReview {
        SinceReview {
            reviewed: ReviewedAt {
                commit_oid: A.into(),
                submitted_at_ms: 500,
            },
            head_oid: head.into(),
            new_commits: Some(vec![]),
            force_pushes: 0,
            reviewed_found: true,
            files: vec![FileChange {
                path: "x".into(),
                kind: FileChangeKind::Added,
                dir: false,
                in_pr: None,
            }],
            files_complete: true,
        }
    }

    /// NEX-38: "not reviewed" and "unknown" stay apart; stored changes show
    /// only for the pair of commits the PR holds now.
    #[tokio::test]
    async fn changes_show_only_for_the_current_pair() {
        let dir = Dir::new("since-pair");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let store = |p: PrRecord, at: i64| fetch("s", at, true, vec![p]);

        cache
            .record_section_fetch(store(reviewed_on(B, None), 100))
            .await
            .unwrap();
        let d = summary(&cache, 1, 1).await.details.unwrap();
        assert_eq!(d.my_review, None, "not asked for: unknown");
        assert!(!d.changed_since_my_review());

        cache
            .record_section_fetch(store(reviewed_on(B, Some(None)), 200))
            .await
            .unwrap();
        assert_eq!(
            summary(&cache, 1, 1).await.details.unwrap().my_review,
            Some(None)
        );

        cache
            .record_section_fetch(store(reviewed_on(B, Some(Some(A))), 300))
            .await
            .unwrap();
        assert!(
            summary(&cache, 1, 1)
                .await
                .details
                .unwrap()
                .changed_since_my_review()
        );
        cache
            .record_since_review(id(1, 1), 300, changes(B))
            .await
            .unwrap();
        let shown = cache.get_pr(id(1, 1)).await.unwrap().unwrap().since_review;
        assert_eq!(shown, Some(changes(B)));
        // NEX-52: a PR that is not cached is an error, not a silent no-op.
        let err = cache
            .record_since_review(id(1, 99), 300, changes(B))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("no cached PR"), "{err}");

        // A new push: the stored pair is stale and never shown.
        cache
            .record_section_fetch(store(reviewed_on(C, Some(Some(A))), 400))
            .await
            .unwrap();
        assert_eq!(
            cache.get_pr(id(1, 1)).await.unwrap().unwrap().since_review,
            None
        );

        // A review of the head: nothing changed since.
        cache
            .record_section_fetch(store(reviewed_on(C, Some(Some(C))), 500))
            .await
            .unwrap();
        let d = summary(&cache, 1, 1).await.details.unwrap();
        assert!(!d.changed_since_my_review());
    }

    /// The schema rejects a review without its time, a review on a row
    /// that never had details, and changes with files but no reviewed commit.
    #[tokio::test]
    async fn the_schema_rejects_inconsistent_rows() {
        let dir = Dir::new("since-schema");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        let path = cache.path().to_owned();
        drop(cache);
        let conn = Connection::open(&path).unwrap();
        let pk: i64 = conn
            .query_row("SELECT pk FROM pull_requests", [], |r| r.get(0))
            .unwrap();
        for sql in [
            format!("UPDATE pull_requests SET my_review_known = 1 WHERE pk = {pk}"),
            format!("UPDATE pull_requests SET my_review_oid = '{A}' WHERE pk = {pk}"),
            format!(
                "INSERT INTO review_changes (pr_pk, reviewed_oid, reviewed_at_ms, head_oid, fetched_at_ms,
                   force_pushes, reviewed_found, files_json, files_complete)
                 VALUES ({pk}, '{A}', 1, '{B}', 1, 0, 0, '[{{\"path\":\"x\"}}]', 0)"
            ),
            format!(
                "INSERT INTO review_changes (pr_pk, reviewed_oid, reviewed_at_ms, head_oid, fetched_at_ms,
                   force_pushes, reviewed_found, files_json, files_complete)
                 VALUES ({pk}, 'short', 1, '{B}', 1, 0, 1, '[]', 1)"
            ),
        ] {
            assert!(conn.execute(&sql, []).is_err(), "accepted: {sql}");
        }
    }
}

mod diffs {
    use super::*;
    use crate::diff::{FileDiff, FileStatus, PrDiff};

    fn diff(head: &str, at: i64, paths: &[&str]) -> PrDiff {
        PrDiff {
            head_oid: head.repeat(40),
            base_oid: "b".repeat(40),
            base_ref: None,
            files: paths
                .iter()
                .map(|p| FileDiff {
                    path: (*p).into(),
                    previous_path: None,
                    status: FileStatus::Modified,
                    additions: 1,
                    deletions: 0,
                    patch: Some("@@ -1 +1,2 @@\n a\n+b".into()),
                    blob_oid: None,
                })
                .collect(),
            files_total: paths.len() as u64,
            fetched_at_ms: at,
            blob_oids_known: true,
        }
    }

    /// NEX-29: a newer diff replaces the whole set, in order; an older
    /// fetch changes nothing; no row means "never fetched".
    #[tokio::test]
    async fn a_diff_is_replaced_whole_and_only_by_a_newer_fetch() {
        let dir = Dir::new("diff-store");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        assert_eq!(cache.get_pr_diff(id(1, 1)).await.unwrap(), None);
        cache
            .record_pr_diff(id(1, 1), 200, diff("a", 200, &["x.rs", "y.rs", "z.rs"]))
            .await
            .unwrap();
        cache
            .record_pr_diff(id(1, 1), 300, diff("c", 300, &["b.rs", "a.rs"]))
            .await
            .unwrap();
        cache
            .record_pr_diff(id(1, 1), 250, diff("d", 250, &["old.rs"]))
            .await
            .unwrap();
        let stored = cache.get_pr_diff(id(1, 1)).await.unwrap().unwrap();
        assert_eq!(stored, diff("c", 300, &["b.rs", "a.rs"]));
        assert!(
            cache
                .record_pr_diff(id(9, 9), 400, diff("a", 400, &["x"]))
                .await
                .is_err(),
            "a diff for a PR the cache does not hold"
        );
    }

    /// NEX-107: after the clock stepped back, a new diff replaces the one
    /// stored "in the future"; an out-of-order reply is still refused
    /// (above).
    #[tokio::test]
    async fn a_diff_after_a_clock_step_back_is_stored() {
        let dir = Dir::new("diff-clock-step");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        let day = 86_400_000;
        cache
            .record_pr_diff(id(1, 1), 10 * day, diff("a", 10 * day, &["x.rs"]))
            .await
            .unwrap();
        cache
            .record_pr_diff(id(1, 1), 9 * day, diff("c", 9 * day, &["y.rs"]))
            .await
            .unwrap();
        let stored = cache.get_pr_diff(id(1, 1)).await.unwrap().unwrap();
        assert_eq!(stored, diff("c", 9 * day, &["y.rs"]));
    }

    /// NEX-156: Viewed marks are their own read: never read is `None`,
    /// not "unviewed"; a newer read replaces the whole set (a path it does
    /// not list is unknown again); an older read changes nothing; storing
    /// a diff keeps them; the database refuses a state it does not know.
    #[tokio::test]
    async fn viewed_marks_are_stored_whole_and_only_by_a_newer_read() {
        use crate::diff::{Viewed, ViewedFiles};
        let dir = Dir::new("viewed-store");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        assert_eq!(cache.get_pr_viewed(id(1, 1)).await.unwrap(), None);
        let marks = |at: i64, files: &[(&str, Viewed)], complete| ViewedFiles {
            head_oid: "e15e40d099bb09c62c4bc549a0d58397917efb45".into(),
            files: files.iter().map(|(p, v)| ((*p).to_owned(), *v)).collect(),
            complete,
            fetched_at_ms: at,
        };
        let first = marks(
            200,
            &[("a.rs", Viewed::Viewed), ("b.rs", Viewed::Changed)],
            true,
        );
        cache
            .record_pr_viewed(id(1, 1), 200, first.clone())
            .await
            .unwrap();
        assert_eq!(cache.get_pr_viewed(id(1, 1)).await.unwrap(), Some(first));
        let newer = marks(300, &[("a.rs", Viewed::Unviewed)], false);
        cache
            .record_pr_viewed(id(1, 1), 300, newer.clone())
            .await
            .unwrap();
        let older = marks(250, &[("c.rs", Viewed::Viewed)], true);
        cache.record_pr_viewed(id(1, 1), 250, older).await.unwrap();
        cache
            .record_pr_diff(id(1, 1), 400, diff("d", 400, &["a.rs"]))
            .await
            .unwrap();
        assert_eq!(
            cache.get_pr_viewed(id(1, 1)).await.unwrap(),
            Some(newer.clone())
        );
        assert!(
            cache.record_pr_viewed(id(9, 9), 500, newer).await.is_err(),
            "marks for a PR the cache does not hold"
        );
        let conn = Connection::open(cache.path()).unwrap();
        let insert = |state: &str| {
            conn.execute(
                "INSERT INTO pr_viewed_files (pr_pk, path, state)
                 SELECT pr_pk, 'x.rs', ?1 FROM pr_viewed",
                [state],
            )
        };
        let bad = insert("maybe").unwrap_err().to_string();
        assert!(
            bad.contains("CHECK"),
            "a state the schema does not know: {bad}"
        );
        assert_eq!(insert("viewed").unwrap(), 1);
    }

    /// NEX-107: pruning a PR removes the text of its diff's blobs too;
    /// retention means the text is gone.
    #[tokio::test]
    async fn a_pruned_pr_takes_its_blobs() {
        use crate::diff::Blob;
        let dir = Dir::new("prune-blobs");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch(
                "s",
                0,
                true,
                vec![pr(1, 1, "a", 1), pr(1, 2, "b", 1)],
            ))
            .await
            .unwrap();
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        for (n, oid) in [(1, &a), (2, &b)] {
            let mut d = diff("1", 0, &["x.rs"]);
            d.files[0].blob_oid = Some(oid.clone());
            cache.record_pr_diff(id(1, n), 0, d).await.unwrap();
        }
        let text = |t: &str| Blob::Text(t.into());
        cache
            .record_blobs(
                0,
                vec![
                    (a.clone(), text("fn a() {}\n")),
                    (b.clone(), text("fn b() {}\n")),
                ],
            )
            .await
            .unwrap();
        // PR 2 leaves the section; a month later it is pruned.
        cache
            .record_section_fetch(fetch("s", 1, true, vec![pr(1, 1, "a", 1)]))
            .await
            .unwrap();
        let day = 86_400_000;
        assert_eq!(cache.prune(31 * day, vec!["s".into()]).await.unwrap(), 1);
        let kept = cache.get_blobs(vec![a.clone(), b.clone()]).await.unwrap();
        assert_eq!(
            kept.iter().map(|(o, _)| o.clone()).collect::<Vec<_>>(),
            [a],
            "only the blob a stored diff names stays"
        );
    }

    /// NEX-72: a blob is kept while a stored diff names it, and goes when
    /// the diff that named it is replaced. A blob no diff names is not
    /// stored. The schema refuses what is not an object ID.
    #[tokio::test]
    async fn blobs_live_as_long_as_a_stored_diff_names_them() {
        use crate::diff::Blob;
        let dir = Dir::new("diff-blobs");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let named = |oid: &str, at| {
            let mut d = diff("1", at, &["x.rs"]);
            d.files[0].blob_oid = Some(oid.to_owned());
            d
        };
        cache
            .record_pr_diff(id(1, 1), 200, named(&a, 200))
            .await
            .unwrap();
        let blobs = vec![
            (a.clone(), Blob::Text("fn a() {}\n".into())),
            (b.clone(), Blob::Binary),
        ];
        cache.record_blobs(210, blobs).await.unwrap();
        let both = vec![a.clone(), b.clone()];
        assert_eq!(
            cache.get_blobs(both.clone()).await.unwrap(),
            [(a.clone(), Blob::Text("fn a() {}\n".into()))],
            "b is named by no diff"
        );
        // A stored blob never changes.
        cache
            .record_blobs(220, vec![(a.clone(), Blob::TooLarge)])
            .await
            .unwrap();
        assert_eq!(
            cache.get_blobs(vec![a.clone()]).await.unwrap(),
            [(a.clone(), Blob::Text("fn a() {}\n".into()))]
        );
        // The diff moves on to b: a goes, b can be stored.
        cache
            .record_pr_diff(id(1, 1), 300, named(&b, 300))
            .await
            .unwrap();
        cache
            .record_blobs(310, vec![(b.clone(), Blob::TooLarge)])
            .await
            .unwrap();
        assert_eq!(
            cache.get_blobs(both).await.unwrap(),
            [(b.clone(), Blob::TooLarge)]
        );
        assert_eq!(
            cache.get_pr_diff(id(1, 1)).await.unwrap().unwrap(),
            named(&b, 300)
        );
        // Not an object ID: refused, and the stored diff stays.
        assert!(
            cache
                .record_pr_diff(id(1, 1), 400, named("not-an-oid", 400))
                .await
                .is_err()
        );
        assert_eq!(
            cache.get_pr_diff(id(1, 1)).await.unwrap().unwrap(),
            named(&b, 300)
        );
    }
}

mod events {
    use super::*;
    use crate::events::{EventRecord, OlderEvents, RETENTION, RepoEvents};

    const NOW: i64 = 1_800_000_000_000;

    pub(super) fn ev(id: u64, at: i64) -> EventRecord {
        EventRecord {
            key: format!("activity:{id}"),
            repo_db_id: 1,
            kind: "push".into(),
            git_ref: "refs/heads/main".into(),
            before_oid: Some("a".repeat(40)),
            after_oid: Some("b".repeat(40)),
            actor_login: Some("lena".into()),
            actor_db_id: Some(7),
            actor_kind: ngt_proto::AuthorKind::Unknown,
            occurred_at: "2026-09-26T10:00:00Z".into(),
            occurred_at_ms: at,
        }
    }

    pub(super) fn run(events: Vec<EventRecord>, etag: &str, since: Option<i64>) -> RepoEvents {
        RepoEvents {
            repo_db_id: 1,
            events,
            etag: Some(etag.into()),
            complete_since_ms: since,
            not_modified: false,
            older_cursor: None,
        }
    }

    /// NEX-414: a page with a filter reads on past a whole step of events
    /// that do not pass, until `limit` rows pass or no event is left. Its
    /// pages together hold every row that passes once, with or without a
    /// window, and the window holds for each step.
    #[tokio::test]
    async fn a_filtered_page_reads_on_until_it_is_full() {
        use crate::events::{FEED_LIMIT, Filter, Pick};
        let dir = Dir::new("activity-filtered-page");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", NOW, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        // Every 701st event is max's; the odd ones are from before `SINCE`.
        const SINCE: i64 = NOW - 10_000;
        let all = 2 * FEED_LIMIT as u64 + 1_000;
        let events: Vec<EventRecord> = (1..=all)
            .map(|id| {
                let mut e = ev(id, if id % 2 == 1 { SINCE - 1 } else { SINCE + 1 });
                if id % 701 == 0 {
                    e.actor_login = Some("max".into());
                }
                e
            })
            .collect();
        // Stored in order: `seq` follows the list.
        cache
            .record_repo_events(run(events, "E", None), NOW, NOW)
            .await
            .unwrap();
        let mut found: Vec<u64> = Vec::new();
        for since in [None, Some(SINCE)] {
            // In the order stored, each of max's events once.
            for (start, limit) in [(None, 2), (None, 100), (Some(0), 2), (Some(0), 1)] {
                let mut after = start;
                found.clear();
                loop {
                    let pick = Pick {
                        query: crate::filter::Query::parse("@max").unwrap(),
                        marks: Default::default(),
                    };
                    let page = cache
                        .event_page_where(
                            Filter::default(),
                            since,
                            after,
                            vec![1],
                            limit,
                            Some(pick),
                        )
                        .await
                        .unwrap();
                    assert!(page.rows.len() <= limit);
                    assert_eq!(
                        page.more,
                        page.rows.len() == limit && found.len() + limit < want(since).len()
                    );
                    found.extend(page.rows.iter().map(|r| id_of(&r.event.key)));
                    after = Some(page.next);
                    if !page.more {
                        assert_eq!(page.next, all as i64, "all is done");
                        break;
                    }
                }
                let mut ids = found.clone();
                ids.sort_unstable();
                assert_eq!(ids, want(since), "{since:?} {start:?} {limit}");
            }
        }
        fn id_of(key: &str) -> u64 {
            key.trim_start_matches("activity:").parse().unwrap()
        }
        fn want(since: Option<i64>) -> Vec<u64> {
            (1..=7)
                .map(|n| n * 701)
                .filter(|id| since.is_none() || id % 2 == 0)
                .collect()
        }
    }

    /// NEX-376: the actor's kind round-trips in the feed and the agent's
    /// page: a bot, a person, and not known (a type ngt does not know, or
    /// no actor: a kind with no actor is stored as not known). The schema
    /// refuses a kind ngt never writes, and a kind with no actor.
    #[tokio::test]
    async fn an_actors_kind_round_trips() {
        use ngt_proto::AuthorKind::{Bot, Unknown, User};
        let dir = Dir::new("activity-actor-kind");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", NOW, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        let mut bot = ev(1, NOW - 40);
        bot.actor_login = Some("dependabot[bot]".into());
        bot.actor_kind = Bot;
        let mut person = ev(2, NOW - 30);
        person.actor_kind = User;
        let unknown = ev(3, NOW - 20);
        let mut nobody = ev(4, NOW - 10);
        nobody.actor_login = None;
        nobody.actor_db_id = None;
        nobody.actor_kind = Bot;
        cache
            .record_repo_events(
                run(vec![nobody, unknown, person, bot], "E", Some(NOW - 100)),
                NOW,
                NOW,
            )
            .await
            .unwrap();
        let want = [
            ("activity:4", Unknown),
            ("activity:3", Unknown),
            ("activity:2", User),
            ("activity:1", Bot),
        ];
        let window = Window {
            since_ms: Some(NOW - 1_000),
            after: None,
            marks: [(1, 0)].into(),
            now_ms: NOW,
        };
        let feed = cache
            .event_feed(crate::events::Filter::default(), window, vec![1])
            .await
            .unwrap();
        let kinds: Vec<_> = feed
            .rows
            .iter()
            .map(|r| (r.event.key.as_str(), r.event.actor_kind))
            .collect();
        assert_eq!(kinds, want);
        let page = cache
            .event_page(crate::events::Filter::default(), None, None, vec![1], 50)
            .await
            .unwrap();
        let mut kinds: Vec<_> = page
            .rows
            .iter()
            .map(|r| (r.event.key.as_str(), r.event.actor_kind))
            .collect();
        kinds.sort_unstable_by_key(|k| k.0);
        let mut want = want;
        want.sort_unstable_by_key(|k| k.0);
        assert_eq!(kinds, want);
        let path = cache.path().to_owned();
        drop(cache);
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        for sql in [
            "UPDATE events SET actor_kind = 'app' WHERE event_key = 'activity:1'",
            "UPDATE events SET actor_kind = 'Bot' WHERE event_key = 'activity:1'",
            "UPDATE events SET actor_kind = 'bot' WHERE event_key = 'activity:4'",
        ] {
            assert!(conn.execute(sql, []).is_err(), "accepted: {sql}");
        }
    }

    /// NEX-272 (founder 2026-11-01): a repo that left my world keeps its
    /// stored events, but they do not show: not in the rows, the total
    /// or the new count. When it is back in the world, they show again.
    #[tokio::test]
    async fn events_of_a_repo_outside_my_world_do_not_show() {
        use crate::events::Filter;
        let dir = Dir::new("activity-outside-world");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", NOW, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        cache
            .record_repo(
                RepoRecord {
                    db_id: 2,
                    node_id: "R_2".into(),
                    full_name: "org/r2".into(),
                    is_private: false,
                },
                10,
            )
            .await
            .unwrap();
        cache
            .record_repo_events(run(vec![ev(1, NOW - 10)], "E", Some(NOW - 100)), NOW, NOW)
            .await
            .unwrap();
        let mut gone = run(vec![ev(2, NOW - 5)], "E2", Some(NOW - 100));
        gone.repo_db_id = 2;
        gone.events[0].repo_db_id = 2;
        cache.record_repo_events(gone, NOW, NOW).await.unwrap();
        let window = Window {
            since_ms: Some(NOW - 1_000),
            after: None,
            marks: [(1, 0), (2, 0)].into(),
            now_ms: NOW,
        };
        let keys = |f: &crate::events::Feed| -> Vec<String> {
            f.rows.iter().map(|r| r.event.key.clone()).collect()
        };
        let mine = cache
            .event_feed(Filter::default(), window.clone(), vec![1])
            .await
            .unwrap();
        assert_eq!(keys(&mine), ["activity:1"]);
        assert_eq!((mine.total, mine.new_count), (1, 1));
        let back = cache
            .event_feed(Filter::default(), window, vec![1, 2])
            .await
            .unwrap();
        assert_eq!(keys(&back), ["activity:2", "activity:1"]);
        assert_eq!((back.total, back.new_count), (2, 2));
    }

    /// NEX-263: the heatmap counts the feed's events per hour over the
    /// last four weeks, whatever the feed's own window. An hour before
    /// the complete history has no count, never 0; a read hour with no
    /// event is 0; the actor filter counts too.
    #[tokio::test]
    async fn the_heat_counts_read_hours_and_leaves_the_rest_unknown() {
        use crate::events::{Filter, HEAT_DAYS};
        use crate::landed::HOUR_MS;
        let dir = Dir::new("activity-heat");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", NOW, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        let hour = NOW.div_euclid(HOUR_MS);
        let at = |back: i64, min: i64| (hour - back) * HOUR_MS + min * 60_000;
        let events = vec![
            ev(1, at(2, 5)),
            ev(2, at(2, 50)),
            ev(3, at(5, 1)),
            // Before the complete history: its hour is not read.
            ev(4, at(20, 1)),
            // Older than four weeks: not in the heat.
            ev(5, at(HEAT_DAYS * 24 + 3, 1)),
        ];
        cache
            .record_repo_events(run(events, "E", Some(at(10, 0))), NOW, NOW)
            .await
            .unwrap();
        // A repo that left my world keeps its stored events, but its
        // hours are not checked: it does not count.
        cache
            .record_repo(
                RepoRecord {
                    db_id: 2,
                    node_id: "R_2".into(),
                    full_name: "org/r2".into(),
                    is_private: false,
                },
                10,
            )
            .await
            .unwrap();
        let mut gone = run(vec![ev(6, at(2, 30))], "E2", Some(at(10, 0)));
        gone.repo_db_id = 2;
        gone.events[0].repo_db_id = 2;
        cache.record_repo_events(gone, NOW, NOW).await.unwrap();
        let window = Window {
            // The feed shows one hour; the heat is four weeks anyway.
            since_ms: Some(NOW - HOUR_MS),
            after: None,
            marks: Default::default(),
            now_ms: NOW,
        };
        let feed = cache
            .event_feed(Filter::default(), window.clone(), vec![1])
            .await
            .unwrap();
        let heat = &feed.heat;
        assert_eq!(heat.hours.len() as i64, HEAT_DAYS * 24);
        let of = |back: i64| {
            let first = heat.first_ms / HOUR_MS;
            heat.hours[usize::try_from(hour - back - first).unwrap()]
        };
        assert_eq!(of(2), Some(2));
        assert_eq!(of(5), Some(1));
        assert_eq!(of(3), Some(0), "read, no event");
        assert_eq!(of(0), Some(0), "the hour now is read once synced");
        assert_eq!(of(20), None, "before the complete history");
        assert_eq!(heat.hours.iter().flatten().sum::<u32>(), 3);
        let jo = cache
            .event_feed(
                Filter {
                    actor: Some("jo".into()),
                    ..Filter::default()
                },
                window,
                vec![1],
            )
            .await
            .unwrap();
        assert_eq!(jo.heat.hours.iter().flatten().sum::<u32>(), 0);
    }

    /// Older reads must return rows beyond the opening budget, stay
    /// capped, and keep the total independent of the payload budget.
    #[tokio::test]
    async fn an_activity_read_can_grow_but_cannot_exceed_its_budget() {
        use crate::events::{FEED_LIMIT, Filter, MAX_FEED_LIMIT};
        let dir = Dir::new("activity-older-budget");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", NOW, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        let count = MAX_FEED_LIMIT + 1;
        let events = (0..count)
            .map(|i| ev(i as u64 + 1, NOW - i as i64))
            .collect();
        cache
            .record_repo_events(run(events, "E", Some(NOW - count as i64)), NOW, NOW)
            .await
            .unwrap();
        let window = Window {
            since_ms: Some(NOW - count as i64),
            after: None,
            marks: [(1, 0), (2, 0)].into(),
            now_ms: 0,
        };
        let first = cache
            .event_feed(Filter::default(), window.clone(), vec![1])
            .await
            .unwrap();
        assert_eq!(first.rows.len(), FEED_LIMIT);
        let next = first.filter.older(first.total).unwrap();
        let more = cache
            .event_feed(next.clone(), window.clone(), vec![1])
            .await
            .unwrap();
        assert_eq!(more.rows.len(), next.limit);
        assert_eq!(more.total, first.total);
        assert_eq!(more.new_count, first.new_count);
        assert!(more.rows.starts_with(&first.rows));
        let capped = cache
            .event_feed(
                Filter {
                    limit: usize::MAX,
                    ..next
                },
                window,
                vec![1],
            )
            .await
            .unwrap();
        assert_eq!(capped.rows.len(), MAX_FEED_LIMIT);
        assert_eq!(capped.total, count as u64);
    }

    async fn keys(cache: &Cache) -> Vec<String> {
        let path = cache.path().to_owned();
        tokio::task::spawn_blocking(move || {
            let conn = Connection::open(path).unwrap();
            let mut stmt = conn
                .prepare("SELECT event_key FROM events ORDER BY occurred_at_ms DESC")
                .unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        })
        .await
        .unwrap()
    }

    /// NEX-219: the activity feed's rows and counts search its window on
    /// `events_time`. `?1 IS NULL OR …` hid the range from the planner:
    /// the counts read every stored event, and the rows read them all
    /// before the sort.
    #[tokio::test]
    async fn the_activity_feed_searches_its_window_by_time() {
        let dir = Dir::new("events-plan");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 1, true, vec![pr(1, 1, "One", 1)]))
            .await
            .unwrap();
        cache
            .record_repo_events(
                run((1..=50).map(|i| ev(i, NOW - i as i64)).collect(), "e", None),
                NOW,
                NOW,
            )
            .await
            .unwrap();
        let plans = cache
            .read(|conn| {
                let plan = |sql: &str, n: usize| -> Vec<String> {
                    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
                    let values: Vec<Option<i64>> = vec![None; n];
                    stmt.query_map(rusqlite::params_from_iter(values), |r| {
                        r.get::<_, String>(3)
                    })
                    .unwrap()
                    .map(Result::unwrap)
                    .collect()
                };
                Ok(vec![
                    ("rows", plan(&read::feed_rows_sql(), 9)),
                    ("counts", plan(&read::feed_counts_sql(), 9)),
                ])
            })
            .await
            .unwrap();
        for (name, plan) in plans {
            assert!(
                plan.iter()
                    .any(|l| l.starts_with("SEARCH e ") && l.contains("occurred_at_ms>?")),
                "{name}: {plan:?}"
            );
            assert!(
                !plan
                    .iter()
                    .any(|l| l == "SCAN e" || l.starts_with("SCAN e ")),
                "{name}: {plan:?}"
            );
        }
        // An agent's page after a cursor walks `seq` from it, also once
        // the cache has statistics of a big events table: a time range
        // there read every event and sorted it (#258 review).
        let plan = cache
            .call(|conn| {
                conn.execute_batch(
                    "ANALYZE;
                     DELETE FROM sqlite_stat1 WHERE tbl = 'events';
                     INSERT INTO sqlite_stat1 VALUES
                       ('events', 'events_time', '108000 2'),
                       ('events', 'events_seq', '108000 1'),
                       ('events', 'events_repo_time', '108000 3600 2');
                     ANALYZE sqlite_schema;",
                )
                .unwrap();
                let mut stmt = conn
                    .prepare(&format!(
                        "EXPLAIN QUERY PLAN {}",
                        read::event_page_sql(true)
                    ))
                    .unwrap();
                let values: Vec<Option<i64>> = vec![None; 8];
                Ok(stmt
                    .query_map(rusqlite::params_from_iter(values), |r| {
                        r.get::<_, String>(3)
                    })
                    .unwrap()
                    .map(Result::unwrap)
                    .collect::<Vec<_>>())
            })
            .await
            .unwrap();
        assert!(
            plan.iter().any(|l| l.contains("events_seq (seq>?)")),
            "{plan:?}"
        );
        assert!(!plan.iter().any(|l| l.contains("TEMP B-TREE")), "{plan:?}");
    }

    /// NEX-159: the bar's values come from the cache: every repo, the
    /// logins of PR authors and of event actors of the last 30 days
    /// (newest first, once each), and PRs, the one opened last first,
    /// then the newest updated. Labels once each, the newest updated
    /// PR's first (NEX-179).
    #[tokio::test]
    async fn completion_values_come_from_rows_and_events() {
        let dir = Dir::new("events-values");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let mut old = pr(2, 7, "Old one", 5);
        old.author_login = Some("mkoenig".into());
        old.labels.push(Label {
            name: "good first issue".into(),
            color: "7057ff".into(),
        });
        let mut second = pr(1, 2, "Second", 20);
        second.labels = vec![Label {
            name: "wip".into(),
            color: "ededed".into(),
        }];
        let mut first = pr(1, 1, "First", 10);
        first.labels.clear();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![first, second, old]))
            .await
            .unwrap();
        let mut late = ev(1, NOW - 10);
        late.actor_login = Some("lena".into());
        let mut early = ev(2, NOW - 1_000);
        early.actor_login = Some("octocat".into());
        // Older than `VALUE_ACTOR_DAYS`: not read.
        let mut old = ev(3, NOW - 31 * crate::ci::DAY_MS);
        old.actor_login = Some("ghost".into());
        cache
            .record_repo_events(run(vec![late, early, old], "E", None), 50, NOW)
            .await
            .unwrap();
        cache
            .mark_opened(
                PrId {
                    host: Host::github_com(),
                    repo_db_id: 2,
                    number: 7,
                },
                NOW,
            )
            .await
            .unwrap();
        let v = cache.completion_values(NOW).await.unwrap();
        assert_eq!(v.repos, ["org/repo1", "org/repo2"]);
        assert_eq!(v.logins, ["lena", "octocat", "mkoenig"]);
        // NEX-179: each label once, the newest updated PR's first.
        assert_eq!(v.labels, ["wip", "bug", "good first issue"]);
        assert_eq!(
            v.prs,
            [
                ("org/repo2#7".to_owned(), "Old one".to_owned()),
                ("org/repo1#2".to_owned(), "Second".to_owned()),
                ("org/repo1#1".to_owned(), "First".to_owned()),
            ]
        );
    }

    /// NEX-92: a resync swaps a repo's history in one transaction. A
    /// reader in a read transaction sees only the old rows, also after the
    /// swap; a new read sees only the new ones, numbered after the old,
    /// under a new cache ID. A swap that fails changes nothing.
    #[tokio::test]
    async fn a_resync_swaps_the_history_in_one_transaction() {
        let dir = Dir::new("events-swap");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let other = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        cache
            .record_repo_events(
                run(
                    vec![ev(1, NOW - 3), ev(2, NOW - 2), ev(3, NOW - 1)],
                    "E1",
                    None,
                ),
                50,
                NOW,
            )
            .await
            .unwrap();
        let old_id = cache.cache_id().await.unwrap();
        let fresh_dir = Dir::new("events-swap-fresh");
        let fresh = Cache::open(&fresh_dir.0, &owner(1, "repo")).unwrap();
        fresh
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        fresh
            .record_repo_events(
                run(vec![ev(4, NOW - 2), ev(5, NOW - 1)], "E2", None),
                60,
                NOW,
            )
            .await
            .unwrap();
        let fresh_path = fresh.path().to_owned();
        drop(fresh);

        let path = cache.path().to_owned();
        let reader = Connection::open(&path).unwrap();
        let rows = |c: &Connection| -> Vec<(String, i64)> {
            c.prepare("SELECT event_key, seq FROM events WHERE repo_db_id = 1 ORDER BY seq")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        reader.execute_batch("BEGIN").unwrap();
        let old = rows(&reader);
        assert_eq!(old.len(), 3);
        let counts = cache
            .swap_repo_history(fresh_path.clone(), 1)
            .await
            .unwrap();
        assert_eq!(counts, (2, 0));
        assert_eq!(
            rows(&reader),
            old,
            "a reader in its transaction sees the old rows"
        );
        reader.execute_batch("COMMIT").unwrap();
        let new = rows(&reader);
        let keys: Vec<&str> = new.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["activity:4", "activity:5"]);
        assert!(
            new[0].1 > old[2].1,
            "new numbers after the old: {new:?} {old:?}"
        );
        let new_id = cache.cache_id().await.unwrap();
        assert_ne!(new_id, old_id, "cursors must answer cursor_gone");
        // A resync is not a rebuild: another ngt of the same owner, opened
        // before it, goes on working (NEX-125).
        assert_eq!(other.cache_id().await.unwrap(), new_id);
        assert!(!other.replaced());

        // A file that is not a cache: the swap fails and changes nothing.
        let broken = fresh_dir.0.join("not-a-cache.db");
        Connection::open(&broken)
            .unwrap()
            .execute_batch("CREATE TABLE unrelated (x)")
            .unwrap();
        assert!(cache.swap_repo_history(broken, 1).await.is_err());
        assert_eq!(rows(&reader), new);
        assert_eq!(cache.cache_id().await.unwrap(), new_id);
    }

    /// NEX-162: older events move the history back only from the state
    /// they were read from. A read that started before another sync moved
    /// the state stores its events (each once) but not its state. The
    /// schema refuses a cursor without a history to go on from.
    #[tokio::test]
    async fn older_events_move_the_history_only_from_their_own_start() {
        let dir = Dir::new("events-older");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        let mut capped = run(vec![ev(1, NOW - 50)], "E1", Some(NOW - 50));
        capped.older_cursor = Some(Some("c2".into()));
        cache.record_repo_events(capped, 50, NOW).await.unwrap();
        let older = |from: Option<&str>, at: i64, cursor: Option<&str>| OlderEvents {
            repo_db_id: 1,
            events: vec![ev(2, at)],
            complete_since_ms: at,
            cursor: cursor.map(str::to_owned),
            from_cursor: from.map(str::to_owned),
            from_complete_ms: NOW - 50,
        };
        assert!(
            cache
                .record_older_events(older(Some("c2"), NOW - 80, Some("c3")), 60)
                .await
                .unwrap()
        );
        let state = cache.event_state(1).await.unwrap();
        assert_eq!(
            (state.complete_since_ms, state.older_cursor.as_deref()),
            (Some(NOW - 80), Some("c3"))
        );
        // A read from the old state: its event is new, its state is not.
        let mut stale = older(Some("c2"), NOW - 99, None);
        stale.events = vec![ev(3, NOW - 99)];
        assert!(!cache.record_older_events(stale, 70).await.unwrap());
        assert_eq!(cache.event_state(1).await.unwrap(), state);
        assert_eq!(
            keys(&cache).await,
            ["activity:1", "activity:2", "activity:3"]
        );
        // A first sync that stops at the cap with no events has no
        // history: no cursor either.
        let path = cache.path().to_owned();
        let refused = tokio::task::spawn_blocking(move || {
            Connection::open(path).unwrap().execute(
                "UPDATE event_sync SET complete_since_ms = NULL WHERE repo_db_id = 1",
                [],
            )
        })
        .await
        .unwrap();
        assert!(refused.is_err(), "a cursor needs a history");
    }

    /// NEX-59: a batch that fails part way (an event of another repo)
    /// stores nothing: the events and the sync state stay as they were.
    /// A later good sync whose history is complete only from a newer time
    /// (the page cap left a gap) moves `complete_since_ms` forward.
    #[tokio::test]
    async fn a_failed_batch_changes_nothing_and_completeness_moves_forward() {
        let dir = Dir::new("events-batch");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        cache
            .record_repo_events(run(vec![ev(1, NOW - 50)], "E1", Some(NOW - 90)), 50, NOW)
            .await
            .unwrap();
        let before = cache.event_state(1).await.unwrap();

        let mut foreign = ev(3, NOW - 10);
        foreign.repo_db_id = 2;
        let bad = run(vec![ev(2, NOW - 20), foreign], "E2", Some(NOW - 30));
        assert!(cache.record_repo_events(bad, 60, NOW).await.is_err());
        assert_eq!(
            keys(&cache).await,
            ["activity:1"],
            "event 2 was rolled back"
        );
        assert_eq!(cache.event_state(1).await.unwrap(), before);

        cache
            .record_repo_events(run(vec![ev(4, NOW - 5)], "E3", Some(NOW - 40)), 70, NOW)
            .await
            .unwrap();
        assert_eq!(
            cache.event_state(1).await.unwrap().complete_since_ms,
            Some(NOW - 40),
            "complete only from the newer time"
        );
    }

    /// One repo's raw sync row: ETag, newest key, history start, cursor,
    /// attempt, success and error (#417).
    type SyncRow = (
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<String>,
        i64,
        Option<i64>,
        Option<String>,
    );

    fn sync_row(cache: &Cache) -> SyncRow {
        Connection::open(cache.path())
            .unwrap()
            .query_row(
                "SELECT etag, newest_key, complete_since_ms, older_cursor, last_attempt_ms,
                        last_success_ms, last_error
                 FROM event_sync WHERE repo_db_id = 1",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .unwrap()
    }

    fn with_cursor(r: RepoEvents, cursor: &str) -> RepoEvents {
        RepoEvents {
            older_cursor: Some(Some(cursor.into())),
            ..r
        }
    }

    async fn events_cache(name: &str) -> (Dir, Cache) {
        let dir = Dir::new(name);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 10, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        (dir, cache)
    }

    /// #417: a sync that ends after a newer one (another process's manual
    /// sync can finish first) adds its unseen events but never replaces
    /// the newer read's state; an older failure changes nothing.
    #[tokio::test]
    async fn a_late_event_sync_never_replaces_a_newer_success() {
        let (_dir, cache) = events_cache("events-late-success").await;
        let newer = with_cursor(
            run(vec![ev(2, NOW - 2)], "new", Some(NOW - 40)),
            "new-cursor",
        );
        cache.record_repo_events(newer, 200, NOW).await.unwrap();
        let stored = sync_row(&cache);
        assert_eq!(
            stored,
            (
                Some("new".into()),
                Some("activity:2".into()),
                Some(NOW - 40),
                Some("new-cursor".into()),
                200,
                Some(200),
                None
            )
        );

        let older = with_cursor(
            run(vec![ev(1, NOW - 9)], "old", Some(NOW - 90)),
            "old-cursor",
        );
        cache.record_repo_events(older, 100, NOW).await.unwrap();
        assert_eq!(sync_row(&cache), stored, "the newer read's state stays");
        assert_eq!(
            keys(&cache).await,
            ["activity:2", "activity:1"],
            "its unseen event is kept"
        );

        let unchanged = RepoEvents {
            not_modified: true,
            ..run(vec![], "old", None)
        };
        cache.record_repo_events(unchanged, 150, NOW).await.unwrap();
        assert_eq!(sync_row(&cache), stored, "an older 304 changes nothing");

        cache
            .record_events_failure(1, 100, "old error".into())
            .await
            .unwrap();
        assert_eq!(sync_row(&cache), stored, "an older failure changes nothing");
    }

    /// #417: after a newer failure, an older success is still the newest
    /// data and is stored, but the newer attempt's error stays; an older
    /// failure never replaces it.
    #[tokio::test]
    async fn a_late_event_sync_keeps_a_newer_failure() {
        let (_dir, cache) = events_cache("events-late-failure").await;
        cache
            .record_repo_events(run(vec![ev(1, NOW - 9)], "first", Some(NOW - 90)), 50, NOW)
            .await
            .unwrap();
        cache
            .record_events_failure(1, 200, "new error".into())
            .await
            .unwrap();
        cache
            .record_events_failure(1, 100, "old error".into())
            .await
            .unwrap();
        let (.., attempt, success, error) = sync_row(&cache);
        assert_eq!(
            (attempt, success, error.as_deref()),
            (200, Some(50), Some("new error"))
        );

        let older = with_cursor(
            run(vec![ev(2, NOW - 2)], "old", Some(NOW - 40)),
            "old-cursor",
        );
        cache.record_repo_events(older, 100, NOW).await.unwrap();
        assert_eq!(
            sync_row(&cache),
            (
                Some("old".into()),
                Some("activity:2".into()),
                Some(NOW - 40),
                Some("old-cursor".into()),
                200,
                Some(100),
                Some("new error".into())
            )
        );
        assert_eq!(keys(&cache).await, ["activity:2", "activity:1"]);
    }

    /// #417, NEX-91: a stored time more than a clock step ahead means the
    /// clock went back: the sync that runs now is the newer news. Two
    /// syncs that started in the same millisecond: the last stored wins.
    #[tokio::test]
    async fn a_clock_step_back_or_an_equal_start_counts_as_newest() {
        use crate::time::CLOCK_STEP_MS;
        let (_dir, cache) = events_cache("events-clock").await;
        let ahead = 10 * CLOCK_STEP_MS;
        cache
            .record_repo_events(
                run(vec![ev(1, NOW - 9)], "ahead", Some(NOW - 90)),
                ahead,
                NOW,
            )
            .await
            .unwrap();
        let stepped = ahead - CLOCK_STEP_MS - 1;
        cache
            .record_events_failure(1, stepped, "after the step".into())
            .await
            .unwrap();
        let (.., attempt, success, error) = sync_row(&cache);
        assert_eq!(
            (attempt, success, error.as_deref()),
            (ahead, Some(ahead), Some("after the step"))
        );
        cache
            .record_repo_events(
                run(vec![ev(2, NOW - 2)], "now", Some(NOW - 40)),
                stepped,
                NOW,
            )
            .await
            .unwrap();
        let (etag, newest, .., success, error) = sync_row(&cache);
        assert_eq!(
            (etag.as_deref(), newest.as_deref(), success, error),
            (Some("now"), Some("activity:2"), Some(stepped), None)
        );
        // Inside the step: older news.
        cache
            .record_repo_events(run(vec![], "inside", None), stepped - 1, NOW)
            .await
            .unwrap();
        assert_eq!(sync_row(&cache).0.as_deref(), Some("now"));

        cache
            .record_repo_events(run(vec![], "twin", None), stepped, NOW)
            .await
            .unwrap();
        assert_eq!(sync_row(&cache).0.as_deref(), Some("twin"));
    }

    /// #417: two processes share the cache. A holds the claim and starts;
    /// B takes it for a manual sync, starts later and stores first; A's
    /// late result keeps B's state, and A's late failure B's success.
    #[tokio::test]
    async fn a_manual_sync_in_another_process_is_not_undone_by_a_late_one() {
        let (dir, a) = events_cache("events-two-processes").await;
        let b = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        assert!(a.claim_events(100, 10_000, false).await.unwrap());
        assert!(!b.claim_events(150, 10_000, false).await.unwrap());
        assert!(b.claim_events(150, 10_000, true).await.unwrap(), "manual");
        b.record_repo_events(run(vec![ev(2, NOW - 2)], "B", Some(NOW - 40)), 150, NOW)
            .await
            .unwrap();
        let stored = sync_row(&b);
        a.record_repo_events(run(vec![ev(1, NOW - 9)], "A", Some(NOW - 90)), 100, NOW)
            .await
            .unwrap();
        assert_eq!(sync_row(&a), stored);
        a.record_events_failure(1, 100, "A failed".into())
            .await
            .unwrap();
        assert_eq!(sync_row(&a), stored);
        assert_eq!(keys(&a).await, ["activity:2", "activity:1"]);
    }

    /// #417: an older-events read that extends the history while a sync
    /// runs is not undone when the sync ends where the history stood.
    #[tokio::test]
    async fn a_sync_keeps_history_read_while_it_ran() {
        let (_dir, cache) = events_cache("events-history-during-sync").await;
        cache
            .record_repo_events(
                with_cursor(run(vec![ev(3, NOW - 30)], "E1", Some(NOW - 50)), "c1"),
                50,
                NOW,
            )
            .await
            .unwrap();
        // The sync starts at 70 and reads (NOW - 50, "c1"); then the
        // older read moves the history on.
        assert!(
            cache
                .record_older_events(
                    OlderEvents {
                        repo_db_id: 1,
                        events: vec![ev(1, NOW - 80)],
                        complete_since_ms: NOW - 80,
                        cursor: Some("c2".into()),
                        from_cursor: Some("c1".into()),
                        from_complete_ms: NOW - 50,
                    },
                    60,
                )
                .await
                .unwrap()
        );
        // It reached the known part: the history is unchanged.
        cache
            .record_repo_events(run(vec![ev(4, NOW - 1)], "E2", None), 70, NOW)
            .await
            .unwrap();
        let (etag, newest, since, cursor, ..) = sync_row(&cache);
        assert_eq!(
            (etag.as_deref(), newest.as_deref(), since, cursor.as_deref()),
            (Some("E2"), Some("activity:4"), Some(NOW - 80), Some("c2"))
        );
    }

    /// NEX-48: events are stored once; a known event never changes; a 304
    /// keeps the ETag and the history; a failure keeps everything;
    /// events past the retention go.
    #[tokio::test]
    async fn events_are_stored_once_and_kept_for_the_retention() {
        let dir = Dir::new("events");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        assert_eq!(cache.world_repos(NOW).await.unwrap(), [1]);

        let old = NOW - RETENTION.as_millis() as i64 - 1;
        cache
            .record_repo_events(
                run(vec![ev(2, NOW - 5), ev(1, old)], "E1", Some(NOW - 9)),
                50,
                NOW - 10,
            )
            .await
            .unwrap();
        let mut again = ev(2, NOW - 5);
        again.kind = "force_push".into();
        cache
            .record_repo_events(run(vec![ev(3, NOW - 1), again], "E2", None), 60, NOW)
            .await
            .unwrap();
        assert_eq!(
            keys(&cache).await,
            ["activity:3", "activity:2"],
            "the old event is gone"
        );
        let state = cache.event_state(1).await.unwrap();
        assert_eq!(state.etag.as_deref(), Some("E2"));
        assert_eq!(state.newest_key.as_deref(), Some("activity:3"));
        assert_eq!(
            state.complete_since_ms,
            Some(NOW - 9),
            "kept when not known anew"
        );

        let unchanged = RepoEvents {
            not_modified: true,
            etag: None,
            ..run(vec![], "x", None)
        };
        cache.record_repo_events(unchanged, 70, NOW).await.unwrap();
        cache
            .record_events_failure(1, 80, "timed out".into())
            .await
            .unwrap();
        let state = cache.event_state(1).await.unwrap();
        assert_eq!(state.etag.as_deref(), Some("E2"));
        assert_eq!(state.last_success_ms, Some(70));
        assert_eq!(keys(&cache).await.len(), 2);

        let path = cache.path().to_owned();
        drop(cache);
        let conn = Connection::open(&path).unwrap();
        let stored_kind: String = conn
            .query_row(
                "SELECT kind FROM events WHERE event_key = 'activity:2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored_kind, "push", "a stored event never changes");
        for sql in [
            "INSERT INTO events (event_key, repo_db_id, kind, git_ref, occurred_at, occurred_at_ms, fetched_at_ms) VALUES ('x', 1, 'push', 'r', 't', 1, 1)",
            "INSERT INTO events (event_key, repo_db_id, kind, git_ref, before_oid, occurred_at, occurred_at_ms, fetched_at_ms) VALUES ('activity:9', 1, 'push', 'r', 'short', 't', 1, 1)",
            "INSERT INTO events (event_key, repo_db_id, kind, git_ref, occurred_at, occurred_at_ms, fetched_at_ms) VALUES ('activity:9', 999, 'push', 'r', 't', 1, 1)",
        ] {
            conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
            assert!(conn.execute(sql, []).is_err(), "accepted: {sql}");
        }
    }

    /// NEX-233: the retention removes old events, so the history is whole
    /// only from the limit on; a start inside the limit stays.
    #[tokio::test]
    async fn the_retention_moves_where_the_history_is_whole() {
        let dir = Dir::new("events-history-start");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        let limit = NOW - RETENTION.as_millis() as i64;
        cache
            .record_repo_events(
                run(vec![ev(1, NOW - 5)], "E1", Some(limit - 9)),
                50,
                NOW - 10,
            )
            .await
            .unwrap();
        let state = cache.event_state(1).await.unwrap();
        assert_eq!(
            state.complete_since_ms,
            Some(limit - 9),
            "inside the limit then"
        );
        cache
            .record_repo_events(run(vec![], "E2", None), 60, NOW)
            .await
            .unwrap();
        let state = cache.event_state(1).await.unwrap();
        assert_eq!(state.complete_since_ms, Some(limit));
    }

    /// A repo with events stays through the prune even without PRs; a
    /// repo with neither goes.
    #[tokio::test]
    async fn the_prune_keeps_repos_with_events() {
        let dir = Dir::new("events-prune");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let repo = |id: u64| RepoRecord {
            db_id: id,
            node_id: format!("R_{id}"),
            full_name: format!("org/r{id}"),
            is_private: false,
        };
        cache.record_repo(repo(1), 10).await.unwrap();
        cache.record_repo(repo(2), 10).await.unwrap();
        cache
            .record_repo_events(run(vec![ev(5, NOW - 5)], "E", None), 20, NOW)
            .await
            .unwrap();
        cache.prune(NOW, vec!["s".into()]).await.unwrap();
        assert_eq!(cache.repo_id("org/r1".into()).await.unwrap(), Some(1));
        assert_eq!(cache.repo_id("org/r2".into()).await.unwrap(), None);
        assert_eq!(keys(&cache).await, ["activity:5"]);
    }

    /// NEX-353: on a first run the daily prune ran between the world
    /// sync's lookup of a `[changes]` repo and its world mark. The repo
    /// row had no PR, event or world row yet, so it went, and the mark
    /// failed: "mark world: FOREIGN KEY constraint failed". The lookup
    /// stores the repo already in my world.
    #[tokio::test]
    async fn a_config_repo_stays_through_a_first_prune() {
        let dir = Dir::new("events-config-prune");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let repo = RepoRecord {
            db_id: 3,
            node_id: "R_3".into(),
            full_name: "cli/cli".into(),
            is_private: false,
        };
        cache.record_config_repo(repo, NOW - 20, NOW).await.unwrap();
        let pruned = cache.prune_if_due(NOW, vec!["s".into()]).await.unwrap();
        assert!(pruned.is_some(), "the first prune of a new cache runs");
        assert_eq!(cache.repo_id("cli/cli".into()).await.unwrap(), Some(3));
        cache.mark_world(vec![3], NOW).await.unwrap();
        assert_eq!(cache.world_repos(NOW).await.unwrap(), [3]);
    }

    /// NEX-49: the feed hides branch events unless asked, says how many it
    /// hides, filters by kind, repo and person in any case, keeps the time
    /// window, and orders newest first.
    #[tokio::test]
    async fn the_feed_filters_and_says_what_it_hides() {
        use crate::events::{Filter, Since};
        let dir = Dir::new("events-feed");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        for id in [1, 2] {
            cache
                .record_repo(
                    RepoRecord {
                        db_id: id,
                        node_id: format!("R_{id}"),
                        full_name: format!("org/r{id}"),
                        is_private: false,
                    },
                    10,
                )
                .await
                .unwrap();
        }
        let e = |id: u64, repo: u64, kind: &str, who: &str, ago: i64| {
            let mut x = ev(id, NOW - ago);
            x.repo_db_id = repo;
            x.kind = kind.into();
            x.actor_login = Some(who.into());
            x
        };
        let r1 = vec![
            e(15, 1, "push", "lena", 1),
            e(14, 1, "branch_deletion", "bot", 2),
            e(13, 1, "pr_merge", "Lena", 3),
            e(11, 1, "push", "jdoe", 10_000),
        ];
        let r2 = vec![e(12, 2, "force_push", "jdoe", 4)];
        for (repo, events) in [(1, r1), (2, r2)] {
            let mut r = run(events, "E", Some(NOW - 100_000));
            r.repo_db_id = repo;
            cache.record_repo_events(r, NOW - 5, NOW).await.unwrap();
        }
        let feed = |f: Filter, since: i64| {
            let cache = cache.clone();
            let window = crate::cache::Window {
                since_ms: Some(since),
                after: None,
                marks: Default::default(),
                now_ms: 0,
            };
            async move { cache.event_feed(f, window, vec![1, 2]).await.unwrap() }
        };
        let all = Filter {
            limit: crate::events::FEED_LIMIT,
            repo: None,
            actor: None,
            kinds: vec![],
            since: Since::LastLooked,
        };
        let keys = |f: &crate::events::Feed| -> Vec<String> {
            f.rows.iter().map(|r| r.event.key.clone()).collect()
        };
        let got = feed(all.clone(), NOW - 1_000).await;
        assert_eq!(keys(&got), ["activity:15", "activity:13", "activity:12"]);
        assert_eq!((got.total, got.hidden), (3, 1));
        assert_eq!(got.rows[2].repo, "org/r2");
        assert_eq!((got.repos, got.failing), (2, 0));
        assert_eq!(got.synced_at_ms, Some(NOW - 5));
        assert_eq!(got.complete_since_ms, Some(NOW - 100_000));

        let branches = feed(
            Filter {
                kinds: vec!["branch_creation".into(), "branch_deletion".into()],
                ..all.clone()
            },
            NOW - 1_000,
        )
        .await;
        assert_eq!(
            (keys(&branches), branches.hidden),
            (vec!["activity:14".to_owned()], 0)
        );

        let lena = feed(
            Filter {
                actor: Some("LENA".into()),
                repo: Some("ORG/R1".into()),
                ..all.clone()
            },
            NOW - 1_000,
        )
        .await;
        assert_eq!(keys(&lena), ["activity:15", "activity:13"]);

        let longer = feed(all.clone(), NOW - 20_000).await;
        assert_eq!(longer.total, 4, "the older push is in a longer window");

        cache
            .record_events_failure(2, NOW, "timed out".into())
            .await
            .unwrap();
        assert_eq!(feed(all.clone(), NOW - 1_000).await.failing, 1);

        // NEX-144: a repo of my world that never synced counts as not
        // synced, and the feed is not "synced" until it has, as in landed.
        cache
            .record_repo(
                RepoRecord {
                    db_id: 3,
                    node_id: "R_3".into(),
                    full_name: "org/r3".into(),
                    is_private: false,
                },
                10,
            )
            .await
            .unwrap();
        let window = crate::cache::Window {
            since_ms: Some(NOW - 1_000),
            after: None,
            marks: Default::default(),
            now_ms: 0,
        };
        let three = cache.event_feed(all, window, vec![1, 2, 3]).await.unwrap();
        assert_eq!(
            (three.repos, three.unsynced, three.synced_at_ms),
            (2, 1, None)
        );
    }

    /// NEX-60 (P5): a repo stays in my world for 14 days after its last
    /// PR leaves my sections, then goes; the feed's sync state counts only
    /// my world, so a dropped repo's failure or age does not show.
    #[tokio::test]
    async fn the_world_is_sticky_and_scopes_the_feed_state() {
        use crate::events::{Filter, STAY, Since};
        let dir = Dir::new("events-world");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", NOW - 20, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        let stay = STAY.as_millis() as i64;
        cache.mark_world(vec![1], NOW).await.unwrap();
        // The PR leaves the section.
        cache
            .record_section_fetch(fetch("s", NOW - 10, true, vec![]))
            .await
            .unwrap();
        assert_eq!(cache.world_repos(NOW + 1_000 - stay).await.unwrap(), [1]);
        assert!(
            cache.world_repos(NOW + 1_000).await.unwrap().is_empty(),
            "gone once the stay is over"
        );

        cache
            .record_repo(
                RepoRecord {
                    db_id: 2,
                    node_id: "R_2".into(),
                    full_name: "org/r2".into(),
                    is_private: false,
                },
                10,
            )
            .await
            .unwrap();
        cache
            .record_repo_events(run(vec![ev(1, NOW - 5)], "E", Some(NOW - 9)), NOW - 5, NOW)
            .await
            .unwrap();
        cache
            .record_events_failure(2, NOW, "timed out".into())
            .await
            .unwrap();
        let window = crate::cache::Window {
            since_ms: Some(NOW - 1_000),
            after: None,
            marks: Default::default(),
            now_ms: 0,
        };
        let all = Filter {
            limit: crate::events::FEED_LIMIT,
            repo: None,
            actor: None,
            kinds: vec![],
            since: Since::LastLooked,
        };
        let feed = cache.event_feed(all, window, vec![1]).await.unwrap();
        assert_eq!(
            (feed.repos, feed.failing),
            (1, 0),
            "repo 2 is not in my world"
        );
    }
}

/// NEX-53: after a rename, the old name still finds the repo and its PRs
/// (ADR 0006). A repo that has the name now wins over one that had it.
#[tokio::test]
async fn old_repo_names_still_resolve() {
    let dir = Dir::new("repo-rename");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 7, "a", 10)]))
        .await
        .unwrap();
    let mut moved = pr(1, 7, "a", 20);
    moved.repo.full_name = "org/renamed".into();
    cache
        .record_section_fetch(fetch("s", 200, true, vec![moved]))
        .await
        .unwrap();
    let id = |name: &str| cache.find_pr(name.into(), 7);
    assert_eq!(
        id("org/repo1").await.unwrap().map(|p| p.repo_db_id),
        Some(1)
    );
    assert_eq!(
        id("ORG/renamed").await.unwrap().map(|p| p.repo_db_id),
        Some(1)
    );
    assert_eq!(cache.repo_id("org/repo1".into()).await.unwrap(), Some(1));

    // A new repo takes the old name: the name now means the new repo.
    cache
        .record_repo(
            RepoRecord {
                db_id: 2,
                node_id: "R_2".into(),
                full_name: "org/repo1".into(),
                is_private: false,
            },
            300,
        )
        .await
        .unwrap();
    assert_eq!(cache.repo_id("org/repo1".into()).await.unwrap(), Some(2));
    assert_eq!(cache.repo_id("org/renamed".into()).await.unwrap(), Some(1));
}

/// NEX-53: a detail snapshot keeps the head its checks belong to, also
/// when a newer list fetch moves the PR row's head.
#[tokio::test]
async fn a_detail_snapshot_keeps_its_own_head() {
    let dir = Dir::new("detail-head");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let a = "a".repeat(40);
    let b = "b".repeat(40);
    let mut d = detail(vec![check("run:1", "SUCCESS")], vec![]);
    d.pr = with_ci(pr(1, 1, "a", 10), Some(CiState::Success), None);
    cache.record_pr_detail(100, d).await.unwrap();
    let mut newer = with_ci(pr(1, 1, "a", 20), Some(CiState::Pending), None);
    newer.details.as_mut().unwrap().head_sha = Some(b.clone());
    cache
        .record_section_fetch(fetch("s", 200, true, vec![newer]))
        .await
        .unwrap();
    let v = cache.get_pr(id(1, 1)).await.unwrap().unwrap();
    assert_eq!(v.detail.unwrap().head_sha, Some(a));
    assert_eq!(v.summary.details.unwrap().head_sha, Some(b));
}

/// NEX-53: rules ALTER TABLE cannot add are triggers: a head that is not
/// an object ID, or a success after the last attempt, is refused.
#[tokio::test]
async fn the_schema_refuses_bad_heads_and_sync_times() {
    let dir = Dir::new("schema-triggers");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut bad = with_ci(pr(1, 1, "a", 10), None, None);
    bad.details.as_mut().unwrap().head_sha = Some("abc".into());
    assert!(
        cache
            .record_section_fetch(fetch("s", 100, true, vec![bad]))
            .await
            .is_err()
    );
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    let path = cache.path().to_owned();
    drop(cache);
    let conn = Connection::open(&path).unwrap();
    for sql in [
        "UPDATE pull_requests SET head_sha = 'short'",
        "UPDATE sync_state SET last_synced_at_ms = last_attempt_at_ms + 1",
    ] {
        assert!(conn.execute(sql, []).is_err(), "accepted: {sql}");
    }
}

/// NEX-53: marking a PR of another host as opened is an error, not a
/// silent no-op.
#[tokio::test]
async fn marking_another_hosts_pr_is_an_error() {
    let dir = Dir::new("mark-opened-host");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut other = id(1, 1);
    other.host = Host::parse("ghe.example.com").unwrap();
    assert!(cache.mark_opened(other, 100).await.is_err());
    assert!(cache.mark_opened(id(1, 1), 100).await.is_ok());
}

/// NEX-263: the life line facts are stored with the detail and read back
/// as they were; a detail read without them reads as not asked. NEX-384:
/// the journey's facts too, and a life stored before them has none.
#[tokio::test]
async fn the_life_line_facts_round_trip() {
    use crate::life::{Actor, Item, ItemKind, JourneyFacts};
    let dir = Dir::new("life-round-trip");
    let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut d = detail(vec![], vec![]);
    let review = ReviewRecord {
        author_login: Some("lena-s".into()),
        author_kind: ngt_proto::AuthorKind::Bot,
        state: "APPROVED".into(),
        submitted_at_ms: Some(40),
        body: None,
    };
    let item = |kind, at_ms| Item { kind, at_ms };
    let life = crate::life::Life {
        merged_at_ms: Some(90),
        closed_at_ms: Some(90),
        reviews: vec![review.clone()],
        reviews_total: 3,
        journey: Some(JourneyFacts {
            draft: false,
            items: vec![
                item(ItemKind::Ready, 10),
                item(ItemKind::Draft, 20),
                item(ItemKind::Queued, 30),
                item(ItemKind::Unqueued { reason: None }, 31),
                item(
                    ItemKind::Dismissed {
                        previous: Some("APPROVED".into()),
                        review: Some(review.clone()),
                    },
                    35,
                ),
                item(
                    ItemKind::Dismissed {
                        previous: Some("CHANGES_REQUESTED".into()),
                        review: None,
                    },
                    36,
                ),
                item(
                    ItemKind::Unqueued {
                        reason: Some("merged".into()),
                    },
                    90,
                ),
            ],
            items_total: 9,
            approvals: vec![review],
            approvals_total: 4,
            merged_by: Some(Actor {
                login: "rust-bors".into(),
                kind: ngt_proto::AuthorKind::Bot,
            }),
        }),
    };
    d.life = Some(life.clone());
    c.record_pr_detail(200, d).await.unwrap();
    let life_of = |c: &Cache| {
        let c = c.clone();
        async move {
            c.get_pr(id(1, 1))
                .await
                .unwrap()
                .unwrap()
                .detail
                .unwrap()
                .life
        }
    };
    assert_eq!(life_of(&c).await, Some(life.clone()));
    let mut d = detail(vec![], vec![]);
    let before = crate::life::Life {
        journey: None,
        ..life.clone()
    };
    d.life = Some(before.clone());
    c.record_pr_detail(250, d).await.unwrap();
    assert_eq!(life_of(&c).await, Some(before), "no journey: not read");
    c.record_pr_detail(300, detail(vec![], vec![]))
        .await
        .unwrap();
    assert_eq!(life_of(&c).await, None, "not asked: not known");
}

/// NEX-384: the schema refuses a journey whose counts are under the
/// events or approvals held, or whose parts have the wrong type.
#[tokio::test]
async fn the_schema_refuses_a_bad_journey() {
    let dir = Dir::new("journey-rules");
    let path = {
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let mut d = detail(vec![], vec![]);
        d.life = Some(crate::life::Life::default());
        c.record_pr_detail(200, d).await.unwrap();
        c.path().to_owned()
    };
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    let store = |journey: &str| {
        conn.execute(
            "UPDATE pr_detail_state SET life_json = ?1",
            [format!(r#"{{"total": 0, "reviews": []{journey}}}"#)],
        )
    };
    let good = r#""draft": false, "total": 1, "items": [{"kind": "ready", "at": 5}],
                  "approvals_total": 0, "approvals": [], "merged_by": null"#;
    store("").expect("a life from before step 71");
    store(&format!(r#", "journey": {{{good}}}"#)).expect("a journey");
    for bad in [
        good.replace(r#""total": 1"#, r#""total": 0"#),
        good.replace(r#""approvals_total": 0"#, r#""approvals_total": -1"#),
        good.replace(r#""draft": false,"#, ""),
        good.replace(r#""draft": false"#, r#""draft": 0"#),
        good.replace(r#""merged_by": null"#, r#""merged_by": "x""#),
        good.replace(r#", "merged_by": null"#, ""),
        good.replace(r#""items": [{"kind": "ready", "at": 5}]"#, r#""items": {}"#),
    ] {
        assert!(
            store(&format!(r#", "journey": {{{bad}}}"#)).is_err(),
            "{bad}"
        );
    }
    assert!(store(r#", "journey": []"#).is_err());
}

/// NEX-261: when my review was asked, read after a sync of the section.
mod asks {
    use super::*;
    use crate::provider::{Asked, ReviewAsks};

    const NOW: i64 = 10_000_000;
    const HOUR: i64 = 3_600_000;

    fn row(updated: i64) -> PrRecord {
        with_ci(pr(1, 1, "a", updated), Some(CiState::Success), None)
    }

    fn read(at: i64) -> ReviewAsks {
        ReviewAsks {
            node_id: "PR_1_1".into(),
            open: Some(vec![Asked::Login("user1".into())]),
            events: vec![(Asked::Login("User1".into()), at)],
            older: false,
        }
    }

    async fn due(cache: &Cache, now: i64) -> Vec<(String, i64)> {
        cache.asks_due("s".into(), 10, now, HOUR).await.unwrap()
    }

    async fn asked(cache: &Cache) -> Option<i64> {
        summary(cache, 1, 1).await.details.unwrap().asked_at_ms
    }

    /// Never read, updated since, or read an hour ago: due. An older read
    /// never replaces a newer one; a time not known is stored as such.
    #[tokio::test]
    async fn my_request_time_is_stored_and_read_again_when_due() {
        let dir = Dir::new("asks-due");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![row(10)]))
            .await
            .unwrap();
        assert_eq!(
            due(&cache, NOW).await,
            [("PR_1_1".to_owned(), 10)],
            "never read"
        );
        assert_eq!(asked(&cache).await, None);
        cache
            .record_asks(NOW, None, vec![(read(5), 10)])
            .await
            .unwrap();
        assert_eq!(asked(&cache).await, Some(5));
        assert!(due(&cache, NOW).await.is_empty());
        cache
            .record_asks(NOW - 1, None, vec![(read(1), 10)])
            .await
            .unwrap();
        assert_eq!(asked(&cache).await, Some(5), "an older read");
        assert_eq!(due(&cache, NOW + HOUR + 1).await.len(), 1, "an hour on");
        cache
            .record_section_fetch(fetch("s", 200, true, vec![row(20)]))
            .await
            .unwrap();
        assert_eq!(
            due(&cache, NOW).await,
            [("PR_1_1".to_owned(), 20)],
            "updated"
        );
        assert_eq!(asked(&cache).await, None, "not read for this update");
        cache
            .record_asks(NOW + 1, None, vec![(read(9), 20)])
            .await
            .unwrap();
        assert_eq!(asked(&cache).await, Some(9), "asked again");
        let mut two = read(7);
        two.open = Some(vec![Asked::Team("o/a".into()), Asked::Team("o/b".into())]);
        cache
            .record_asks(NOW + 2, None, vec![(two, 20)])
            .await
            .unwrap();
        assert_eq!(asked(&cache).await, None, "which team is mine");
        assert!(due(&cache, NOW + 2).await.is_empty());
    }

    /// The schema refuses a time without its read.
    #[tokio::test]
    async fn a_request_time_needs_its_read() {
        let dir = Dir::new("asks-schema");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![row(10)]))
            .await
            .unwrap();
        let path = cache.path().to_owned();
        drop(cache);
        let conn = Connection::open(path).unwrap();
        for sql in [
            "UPDATE pull_requests SET asked_at_ms = 5",
            "UPDATE pull_requests SET asked_read_ms = 5",
            "UPDATE pull_requests SET asked_updated_ms = 5",
        ] {
            assert!(conn.execute(sql, []).is_err(), "accepted: {sql}");
        }
    }
}

/// NEX-261: what changed since my latest review, read after a sync.
mod since_my_review {
    use super::*;
    use crate::provider::SinceMyReview;

    const NOW: i64 = 10_000_000;
    const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const REVIEWED: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn row(updated: i64, reviewed: &str) -> PrRecord {
        let mut p = with_ci(pr(1, 1, "a", updated), Some(CiState::Success), None);
        p.details.as_mut().unwrap().my_review = Some(Some(crate::review::ReviewedAt {
            commit_oid: reviewed.into(),
            submitted_at_ms: 5,
        }));
        p
    }

    fn read(commits: Option<u64>) -> SinceMyReview {
        SinceMyReview {
            node_id: "PR_1_1".into(),
            head_oid: HEAD.into(),
            review_oid: REVIEWED.into(),
            review_at_ms: 5,
            review_state: "APPROVED".into(),
            dismissed_from: None,
            dismissed_by_push: None,
            commits,
            forced: 0,
            forced_more: false,
        }
    }

    async fn due(cache: &Cache) -> Vec<(String, i64)> {
        cache.since_due("s".into(), 10, NOW).await.unwrap()
    }

    async fn commits(cache: &Cache) -> Option<Option<u64>> {
        let d = summary(cache, 1, 1).await.details.unwrap();
        d.since.map(|s| s.commits)
    }

    /// Due when the head moved since my review and it was not read for
    /// this head, review and update. An older read never replaces a
    /// newer one; a row shows only what was read for its own head.
    #[tokio::test]
    async fn changes_since_my_review_are_stored_and_read_when_due() {
        let dir = Dir::new("since-mine-due");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![row(10, HEAD)]))
            .await
            .unwrap();
        assert!(due(&cache).await.is_empty(), "the head is what I reviewed");
        cache
            .record_section_fetch(fetch("s", 200, true, vec![row(20, REVIEWED)]))
            .await
            .unwrap();
        assert_eq!(due(&cache).await, [("PR_1_1".to_owned(), 20)]);
        cache
            .record_since(NOW, vec![(read(Some(3)), 20)])
            .await
            .unwrap();
        assert_eq!(commits(&cache).await, Some(Some(3)));
        assert!(due(&cache).await.is_empty());
        cache
            .record_since(NOW - 1, vec![(read(Some(1)), 20)])
            .await
            .unwrap();
        assert_eq!(commits(&cache).await, Some(Some(3)), "an older read");
        // The PR changes: not read for this update, so nothing shows.
        cache
            .record_section_fetch(fetch("s", 300, true, vec![row(30, REVIEWED)]))
            .await
            .unwrap();
        assert_eq!(commits(&cache).await, None, "read for another update");
        assert_eq!(due(&cache).await, [("PR_1_1".to_owned(), 30)]);
        cache
            .record_since(NOW + 1, vec![(read(None), 30)])
            .await
            .unwrap();
        assert_eq!(commits(&cache).await, Some(None), "rewritten: not counted");
    }

    /// The schema refuses facts that cannot be: more force pushes than
    /// none, a dismissal of a review that is not dismissed, or commits
    /// after a head that is the reviewed commit.
    #[tokio::test]
    async fn the_schema_refuses_what_cannot_be() {
        let dir = Dir::new("since-mine-schema");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![row(10, REVIEWED)]))
            .await
            .unwrap();
        cache
            .record_since(NOW, vec![(read(Some(3)), 10)])
            .await
            .unwrap();
        let path = cache.path().to_owned();
        drop(cache);
        let conn = Connection::open(path).unwrap();
        for sql in [
            "UPDATE review_since SET forced_more = 1",
            "UPDATE review_since SET dismissed_from = 'APPROVED'",
            "UPDATE review_since SET dismissed_by_push = 1",
            "UPDATE review_since SET review_oid = head_oid",
            "UPDATE review_since SET commits = -1",
        ] {
            assert!(conn.execute(sql, []).is_err(), "accepted: {sql}");
        }
        conn.execute(
            "UPDATE review_since SET review_state = 'DISMISSED', dismissed_by_push = 1",
            [],
        )
        .unwrap();
    }
}

/// #661: the states of PRs that left their sections.
mod left_states {
    use super::*;
    use crate::time::CLOCK_STEP_MS;

    /// 400 days: after every retention.
    const T: i64 = 400 * 24 * 60 * 60 * 1000;
    const MIN: i64 = 60_000;

    fn node(number: u64) -> String {
        pr(1, number, "", 0).node_id
    }

    async fn store(cache: &Cache, at: i64, prs: Vec<PrRecord>) {
        cache
            .record_section_fetch(fetch("s", at, true, prs))
            .await
            .unwrap();
    }

    /// Store `state` of PR #1 as read alone at `at`.
    async fn read(cache: &Cache, at: i64, state: PrState) -> usize {
        cache
            .record_left_states(vec![(node(1), at + 15 * MIN)], vec![(node(1), state)], at)
            .await
            .unwrap()
    }

    async fn state(cache: &Cache) -> PrState {
        summary(cache, 1, 1).await.state
    }

    fn with(updated: i64, state: PrState, title: &str) -> PrRecord {
        PrRecord {
            state,
            ..pr(1, 1, title, updated)
        }
    }

    /// PR #1 stored open at T and out of its section since T + 1 min.
    async fn left(name: &str) -> (Dir, Cache) {
        let dir = Dir::new(name);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        store(&cache, T, vec![with(10, PrState::Open, "a")]).await;
        store(&cache, T + MIN, vec![]).await;
        (dir, cache)
    }

    /// The read moves the state and its time only. Search finds the PR as
    /// merged; its other facts keep their age; it is asked for no more.
    #[tokio::test]
    async fn a_state_read_alone_moves_only_the_state() {
        let (_dir, cache) = left("left-state").await;
        let before = summary(&cache, 1, 1).await;
        let due = cache.left_states_due(T + 2 * MIN, 10).await.unwrap();
        assert_eq!(due, [node(1)]);
        assert_eq!(read(&cache, T + 2 * MIN, PrState::Merged).await, 1);
        let want = PrSummary {
            state: PrState::Merged,
            ..before
        };
        assert_eq!(summary(&cache, 1, 1).await, want);
        for (words, found) in [("is:merged a", 1), ("is:open a", 0)] {
            let hits = cache.search(words.into(), 10).await.unwrap();
            assert_eq!(hits.hits.len(), found, "{words}");
        }
        let later = cache.left_states_due(T + 60 * MIN, 10).await.unwrap();
        assert!(later.is_empty());
        // The same read again changes no state.
        assert_eq!(read(&cache, T + 3 * MIN, PrState::Merged).await, 0);
    }

    /// A fetch that started before the read keeps the state and stores
    /// its other facts, also with a newer `updatedAt`. Merged is final at
    /// the host: a later fetch that says open is a lag.
    #[tokio::test]
    async fn an_older_fetch_never_turns_a_merged_pr_back() {
        let (_dir, cache) = left("left-merged").await;
        read(&cache, T + 3 * MIN, PrState::Merged).await;
        for at in [T + 2 * MIN, T + 4 * MIN] {
            store(&cache, at, vec![with(at, PrState::Open, "b")]).await;
            let now = summary(&cache, 1, 1).await;
            assert_eq!((now.state, now.title.as_str()), (PrState::Merged, "b"));
        }
        // A read alone never opens it either.
        assert_eq!(read(&cache, T + 5 * MIN, PrState::Open).await, 0);
        assert_eq!(state(&cache).await, PrState::Merged);
    }

    /// Closed is not final: an older fetch keeps it, a newer fetch or a
    /// newer read opens it again.
    #[tokio::test]
    async fn a_reopened_pr_reads_open() {
        let (_dir, cache) = left("left-reopened").await;
        read(&cache, T + 3 * MIN, PrState::Closed).await;
        store(&cache, T + 2 * MIN, vec![with(20, PrState::Open, "b")]).await;
        assert_eq!(state(&cache).await, PrState::Closed);
        store(&cache, T + 4 * MIN, vec![with(30, PrState::Open, "c")]).await;
        assert_eq!(state(&cache).await, PrState::Open);
        read(&cache, T + 5 * MIN, PrState::Closed).await;
        assert_eq!(read(&cache, T + 6 * MIN, PrState::Open).await, 1);
        assert_eq!(state(&cache).await, PrState::Open);
    }

    /// M1: a closed PR can be opened again, so it is asked for too: a day
    /// after its fetch, or after the last read.
    #[tokio::test]
    async fn a_closed_pr_is_due_again_after_a_day() {
        let (_dir, cache) = left("left-closed-due").await;
        let day = 24 * 60 * MIN;
        let at = T + 2 * MIN;
        cache
            .record_left_states(
                vec![(node(1), at + day)],
                vec![(node(1), PrState::Closed)],
                at,
            )
            .await
            .unwrap();
        let due = |at: i64| {
            let cache = cache.clone();
            async move { cache.left_states_due(at, 10).await.unwrap() }
        };
        assert!(due(at + day - 1).await.is_empty());
        assert_eq!(due(at + day).await, [node(1)]);
        assert_eq!(read(&cache, at + day, PrState::Open).await, 1);
        // One that a fetch stored as closed, never asked: a day after it.
        store(
            &cache,
            at,
            vec![PrRecord {
                state: PrState::Closed,
                ..pr(1, 2, "b", 5)
            }],
        )
        .await;
        store(&cache, at + MIN, vec![]).await;
        assert!(!due(at + day - 1).await.contains(&node(2)));
        assert!(due(at + day).await.contains(&node(2)));
    }

    /// M2: what the fetch had said is stored, not guessed from the times.
    /// A read that says what the fetch said changes nothing of it; a
    /// fetch of the merged PR that started before the read says so.
    #[tokio::test]
    async fn a_state_the_fetch_knew_is_not_a_state_read_alone() {
        let (_dir, cache) = left("left-knew").await;
        let fetched = || async {
            cache
                .call(|c| {
                    c.query_row(
                        "SELECT state, state_fetched FROM pull_requests WHERE number = 1",
                        [],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
                    )
                    .map_err(|e| Error::cache("read", e))
                })
                .await
                .unwrap()
        };
        let said = |state: &str, was: Option<&str>| (state.to_owned(), was.map(str::to_owned));
        let links = || async {
            cache
                .call(|c| {
                    let closes = super::super::issues::closes_by_pr(c, &[(1, 1)])?;
                    let read = super::super::issues::links_read(c, &[(1, 1)])?;
                    Ok((closes.len(), read.len()))
                })
                .await
                .unwrap()
        };
        let link = |updated: i64| {
            let links = crate::provider::IssueLinks {
                node_id: node(1),
                links: crate::links::Links {
                    issues: vec![crate::links::Issue {
                        repo: "o/r".into(),
                        number: 7,
                        prs: vec![],
                        more: false,
                    }],
                    more_issues: false,
                },
            };
            cache.record_links(T, vec![(links, updated)])
        };
        // The fetch said open, the read merged.
        read(&cache, T + 5 * MIN, PrState::Merged).await;
        assert_eq!(fetched().await, said("merged", Some("open")));
        link(10).await.unwrap();
        assert_eq!(links().await, (0, 0));
        // A detail read of the merged PR that started just before.
        store(&cache, T + 4 * MIN, vec![with(20, PrState::Merged, "a")]).await;
        assert_eq!(fetched().await, said("merged", None));
        link(20).await.unwrap();
        assert_eq!(links().await, (1, 1));
        // The members an incomplete walk did not see: the fetch knew. Also
        // with a read time from before a backward clock step.
        for at in [T + 9 * MIN, T - 2 * CLOCK_STEP_MS] {
            read(&cache, at, PrState::Merged).await;
            assert_eq!(fetched().await, said("merged", None));
            assert_eq!(links().await, (1, 1));
        }
    }

    /// LOW: a close from before a reopen is not the end of a second close.
    #[tokio::test]
    async fn an_earlier_close_is_not_the_end_of_a_later_one() {
        let (_dir, cache) = left("left-second-close").await;
        let mut d = detail(vec![], vec![]);
        d.pr = with(20, PrState::Closed, "a");
        d.life = Some(crate::life::Life {
            merged_at_ms: None,
            closed_at_ms: Some(T),
            reviews: vec![],
            reviews_total: 0,
            journey: None,
        });
        cache.record_pr_detail(T + 2 * MIN, d).await.unwrap();
        let closed_at = || async {
            let view = cache.get_pr(id(1, 1)).await.unwrap().unwrap();
            view.detail.unwrap().life.unwrap().closed_at_ms
        };
        assert_eq!(closed_at().await, Some(T));
        store(&cache, T + 3 * MIN, vec![with(30, PrState::Open, "a")]).await;
        store(&cache, T + 4 * MIN, vec![]).await;
        read(&cache, T + 5 * MIN, PrState::Closed).await;
        assert_eq!(closed_at().await, None);
        let view = cache.get_pr(id(1, 1)).await.unwrap().unwrap();
        let life = view.detail.as_ref().unwrap().life.as_ref();
        assert!(crate::journey::before_end(view.summary.state, life));
        let end: Option<i64> = cache
            .call(|c| {
                c.execute(
                    "UPDATE pull_requests SET head_ref = 'fix', detail_fetched_at_ms = 1",
                    [],
                )
                .unwrap();
                c.execute(
                    "INSERT INTO landed_sync (repo_db_id, branch, last_attempt_ms)
                     VALUES (1, 'main', 1)",
                    [],
                )
                .unwrap();
                c.query_row(read::BRANCH_PRS_SQL, ["[[1,\"fix\"]]"], |r| r.get(6))
                    .map_err(|e| Error::cache("read", e))
            })
            .await
            .unwrap();
        assert_eq!(end, None, "a push can be after the first close");
    }

    /// A stored state time far ahead is from before a backward clock
    /// step: the fetch, which runs now, is the newer news.
    #[tokio::test]
    async fn a_fetch_after_a_clock_step_moves_the_state() {
        let (_dir, cache) = left("left-step").await;
        let ahead = T + 3 * CLOCK_STEP_MS;
        read(&cache, ahead, PrState::Closed).await;
        store(&cache, T + 2 * MIN, vec![with(20, PrState::Open, "b")]).await;
        assert_eq!(state(&cache).await, PrState::Open);
    }

    /// One claim, one batch: the rows are read in the transaction that
    /// takes the claim, so a second process finds none of them.
    #[tokio::test]
    async fn the_claim_and_its_rows_are_one_step() {
        let (_dir, cache) = left("left-claim").await;
        let now = T + 2 * MIN;
        let claim = |at: i64| cache.claim_left_states(at, at + MIN, 10);
        assert_eq!(claim(now).await.unwrap(), [node(1)]);
        assert!(claim(now).await.unwrap().is_empty(), "held");
        let next = vec![(node(1), now + 15 * MIN)];
        cache.record_left_states(next, vec![], now).await.unwrap();
        cache
            .release_scope("states".into(), now + MIN)
            .await
            .unwrap();
        // The other process decided to read before the answer came.
        assert!(claim(now).await.unwrap().is_empty(), "just asked");
        // With no row due, the claim stays free.
        let free = cache.claim_scope("states".into(), now, now + MIN, false);
        assert!(free.await.unwrap());
    }

    /// A read alone never replaces a newer fetch or a newer read. A
    /// stored time far ahead is from before a backward clock step.
    #[tokio::test]
    async fn a_state_read_never_replaces_newer_news() {
        let (_dir, cache) = left("left-newer").await;
        store(&cache, T + 5 * MIN, vec![with(20, PrState::Open, "b")]).await;
        assert_eq!(read(&cache, T + 4 * MIN, PrState::Closed).await, 0);
        assert_eq!(state(&cache).await, PrState::Open);
        read(&cache, T + 7 * MIN, PrState::Open).await;
        assert_eq!(read(&cache, T + 6 * MIN, PrState::Closed).await, 0);
        assert_eq!(state(&cache).await, PrState::Open);
        let stepped = T - CLOCK_STEP_MS;
        assert_eq!(read(&cache, stepped, PrState::Closed).await, 1);
        assert_eq!(state(&cache).await, PrState::Closed);
    }

    /// Only an open PR that no section holds, fetched within the
    /// retention and not asked for before its next time. PRs never asked
    /// for come first, the last fetched first; then the longest due. A
    /// next time far ahead is from before a backward clock step.
    #[tokio::test]
    async fn the_longest_due_prs_outside_every_section_are_asked_first() {
        let dir = Dir::new("left-due");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let day = 24 * 60 * MIN;
        let old = T - 40 * day;
        store(&cache, old, vec![pr(1, 8, "old", 1)]).await;
        store(&cache, T, vec![pr(1, 1, "a", 1), pr(1, 2, "b", 1)]).await;
        let mut closed = pr(1, 4, "d", 1);
        closed.state = PrState::Closed;
        let all = vec![pr(1, 3, "c", 1), closed, pr(1, 5, "e", 1)];
        store(&cache, T + MIN, all).await;
        store(&cache, T + 2 * MIN, vec![pr(1, 5, "e", 1)]).await;
        let due = |at: i64, limit: usize| {
            let cache = cache.clone();
            async move { cache.left_states_due(at, limit).await.unwrap() }
        };
        let now = T + 3 * MIN;
        assert_eq!(due(now, 1).await, [node(3)]);
        let first = due(now, 10).await;
        assert_eq!(first[0], node(3));
        assert_eq!(first.len(), 3, "#1, #2 and #3: {first:?}");
        let asked = vec![(node(1), now + 20 * MIN), (node(2), now + 10 * MIN)];
        cache.record_left_states(asked, vec![], now).await.unwrap();
        // No answer changed no state, and no read time.
        assert_eq!(state(&cache).await, PrState::Open);
        assert_eq!(due(now, 10).await, [node(3)]);
        assert_eq!(due(now + 10 * MIN, 10).await, [node(3), node(2)]);
        let all = [node(3), node(2), node(1)];
        assert_eq!(due(now + 20 * MIN, 10).await, all);
        assert_eq!(due(now - 3 * day, 10).await, all, "the clock stepped back");
    }

    /// A busy cache: the pass reads its own index, not every PR.
    #[tokio::test]
    async fn the_due_read_uses_its_index() {
        let (_dir, cache) = left("left-plan").await;
        let plan: Vec<String> = cache
            .read(|conn| {
                let mut s = conn
                    .prepare(&format!("EXPLAIN QUERY PLAN {}", read::LEFT_STATES_SQL))
                    .unwrap();
                let rows = s.query_map([1, 1, 1, 1, 1], |r| r.get(3)).unwrap();
                Ok(rows.map(Result::unwrap).collect())
            })
            .await
            .unwrap();
        assert!(plan[0].contains("USING INDEX pr_state_due"), "{plan:?}");
        assert!(!plan.iter().any(|p| p.contains("TEMP B-TREE")), "{plan:?}");
    }

    /// The database refuses a time that is none.
    #[tokio::test]
    async fn a_time_that_is_none_is_refused() {
        let (_dir, cache) = left("left-check").await;
        let refused = cache
            .record_left_states(vec![], vec![(node(1), PrState::Merged)], 0)
            .await;
        assert!(refused.is_err(), "read time");
        let refused = cache
            .record_left_states(vec![(node(1), 0)], vec![], T)
            .await;
        assert!(refused.is_err(), "next time");
        assert_eq!(state(&cache).await, PrState::Open);
    }

    /// `get_pr` shows the landing of a PR that merged after its last
    /// fetch, and says what the older detail cannot know.
    #[tokio::test]
    async fn the_landing_of_a_pr_that_left_shows() {
        use crate::journey::{Kind, State, Why};
        use crate::landed::PrLink;
        let (_dir, cache) = left("left-landing").await;
        let mut d = detail(vec![], vec![]);
        d.life = Some(crate::life::Life {
            merged_at_ms: None,
            closed_at_ms: None,
            reviews: vec![],
            reviews_total: 0,
            journey: Some(crate::life::JourneyFacts {
                draft: false,
                items: vec![],
                items_total: 0,
                approvals: vec![],
                approvals_total: 0,
                merged_by: None,
            }),
        });
        cache.record_pr_detail(T + MIN, d).await.unwrap();
        let commit = (9, T + MIN, "Land it", PrLink::Pr(1));
        search_more::landed(&cache, &[commit], T + 2 * MIN).await;
        let view = cache.get_pr(id(1, 1)).await.unwrap().unwrap();
        assert!(view.landing.is_none(), "open");
        read(&cache, T + 3 * MIN, PrState::Merged).await;
        let view = cache.get_pr(id(1, 1)).await.unwrap().unwrap();
        let landing = view.landing.as_ref().expect("a merged PR");
        assert_eq!(landing.commits[0].oid, format!("{:040}", 9));
        // The detail is from before the merge: no review then is not "no
        // review".
        let j = crate::journey::of_view(&view, T + 4 * MIN);
        for kind in [
            Kind::FirstReview,
            Kind::Approved,
            Kind::Queued,
            Kind::Merged,
        ] {
            let got = j.stage(kind).state;
            assert_eq!(got, State::Unknown(Why::NotRead), "{kind:?}");
        }
        assert_eq!((j.queue_entries, j.drafts), (None, None));
        assert_eq!(view.detail.unwrap().fetched_at_ms, T + MIN);
    }

    /// The closing links read before the merge are not for the PR's last
    /// update: Landed names no issue from them, and a release's list is
    /// not whole.
    #[tokio::test]
    async fn links_from_before_the_merge_are_not_the_last_ones() {
        let (_dir, cache) = left("left-links").await;
        let links = crate::provider::IssueLinks {
            node_id: node(1),
            links: crate::links::Links {
                issues: vec![crate::links::Issue {
                    repo: "o/r".into(),
                    number: 7,
                    prs: vec![],
                    more: false,
                }],
                more_issues: false,
            },
        };
        cache.record_links(T, vec![(links, 10)]).await.unwrap();
        let seen = || async {
            cache
                .call(|c| {
                    let closes = super::super::issues::closes_by_pr(c, &[(1, 1)])?;
                    let read = super::super::issues::links_read(c, &[(1, 1)])?;
                    Ok((closes.len(), read.len()))
                })
                .await
                .unwrap()
        };
        read(&cache, T + 3 * MIN, PrState::Merged).await;
        assert_eq!(seen().await, (0, 0));
        // A fetch of the merged PR with the same update: they are its own.
        let merged = with(10, PrState::Merged, "a");
        store(&cache, T + 4 * MIN, vec![merged]).await;
        assert_eq!(seen().await, (1, 1));
    }

    /// A cache from before step 88 keeps its rows; the PRs that left
    /// their sections are due.
    #[tokio::test]
    async fn a_cache_from_before_gets_its_states_read() {
        let (dir, cache) = left("left-upgrade").await;
        let before = summary(&cache, 1, 1).await;
        let path = cache.path().to_owned();
        drop(cache);
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(UNDO_88).unwrap();
        conn.execute_batch("PRAGMA user_version = 87;").unwrap();
        drop(conn);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        assert_eq!(summary(&cache, 1, 1).await, before);
        let due = cache.left_states_due(T + 2 * MIN, 10).await.unwrap();
        assert_eq!(due, [node(1)]);
        assert_eq!(read(&cache, T + 2 * MIN, PrState::Merged).await, 1);
    }
}

/// NEX-261: the issues a `:next` row closes, read after a sync.
mod issue_links {
    use super::*;
    use crate::links::{Issue, Links};
    use crate::provider::IssueLinks;

    const NOW: i64 = 10_000_000;
    const FRESH: i64 = 30 * 60 * 1000;

    fn read(issue: u64) -> IssueLinks {
        IssueLinks {
            node_id: "PR_1_1".into(),
            links: Links {
                issues: vec![Issue {
                    repo: "o/r".into(),
                    number: issue,
                    prs: vec![],
                    more: false,
                }],
                more_issues: false,
            },
        }
    }

    async fn due(cache: &Cache, now: i64) -> Vec<(String, i64)> {
        cache.links_due("s".into(), 10, now, FRESH).await.unwrap()
    }

    async fn issue(cache: &Cache) -> Option<u64> {
        let d = summary(cache, 1, 1).await.details.unwrap();
        d.links.map(|(l, _)| l.issues[0].number)
    }

    /// Due when never read, read for another update, or read more than
    /// `FRESH` ago. An older read never replaces a newer one; a row shows
    /// only what was read for its own update.
    #[tokio::test]
    async fn links_are_stored_and_read_when_due() {
        let dir = Dir::new("links-due");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let row = |updated| with_ci(pr(1, 1, "a", updated), Some(CiState::Success), None);
        cache
            .record_section_fetch(fetch("s", 100, true, vec![row(10)]))
            .await
            .unwrap();
        assert_eq!(due(&cache, NOW).await, [("PR_1_1".to_owned(), 10)]);
        cache.record_links(NOW, vec![(read(7), 10)]).await.unwrap();
        assert_eq!(issue(&cache).await, Some(7));
        assert!(due(&cache, NOW).await.is_empty());
        assert_eq!(due(&cache, NOW + FRESH + 1).await.len(), 1, "old");
        cache
            .record_links(NOW - 1, vec![(read(8), 10)])
            .await
            .unwrap();
        assert_eq!(issue(&cache).await, Some(7), "an older read");
        cache
            .record_section_fetch(fetch("s", 200, true, vec![row(20)]))
            .await
            .unwrap();
        assert_eq!(issue(&cache).await, None, "read for another update");
        assert_eq!(due(&cache, NOW).await, [("PR_1_1".to_owned(), 20)]);
        cache
            .record_links(NOW + 1, vec![(read(9), 20)])
            .await
            .unwrap();
        assert_eq!(issue(&cache).await, Some(9));
    }

    /// NEX-426: a release's list of fixed issues is whole only with each
    /// PR's closing links read for its own last update, with no more
    /// issues than read.
    #[tokio::test]
    async fn links_count_as_read_only_for_the_prs_own_update() {
        let dir = Dir::new("links-read");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let row = |updated| with_ci(pr(1, 1, "a", updated), Some(CiState::Success), None);
        let read_now = |cache: &Cache| {
            let cache = cache.clone();
            async move {
                cache
                    .call(|c| super::super::issues::links_read(c, &[(1, 1), (1, 2)]))
                    .await
                    .unwrap()
            }
        };
        cache
            .record_section_fetch(fetch("s", 100, true, vec![row(10)]))
            .await
            .unwrap();
        assert!(read_now(&cache).await.is_empty(), "never read");
        cache.record_links(NOW, vec![(read(7), 10)]).await.unwrap();
        assert_eq!(read_now(&cache).await, [(1, 1)].into());
        let mut more = read(7);
        more.links.more_issues = true;
        cache.record_links(NOW + 1, vec![(more, 10)]).await.unwrap();
        assert!(read_now(&cache).await.is_empty(), "more issues than read");
        cache
            .record_links(NOW + 2, vec![(read(7), 10)])
            .await
            .unwrap();
        cache
            .record_section_fetch(fetch("s", 200, true, vec![row(20)]))
            .await
            .unwrap();
        assert!(
            read_now(&cache).await.is_empty(),
            "read for an older update"
        );
    }

    /// The schema refuses links that are not the stored shape.
    #[tokio::test]
    async fn the_schema_refuses_other_shapes() {
        let dir = Dir::new("links-schema");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch(
                "s",
                100,
                true,
                vec![with_ci(pr(1, 1, "a", 10), Some(CiState::Success), None)],
            ))
            .await
            .unwrap();
        cache.record_links(NOW, vec![(read(7), 10)]).await.unwrap();
        let path = cache.path().to_owned();
        drop(cache);
        let conn = Connection::open(path).unwrap();
        for sql in [
            "UPDATE issue_links SET links_json = 'not json'",
            "UPDATE issue_links SET links_json = '[]'",
            "UPDATE issue_links SET links_json = '{\"issues\": [], \"more\": 1}'",
            "UPDATE issue_links SET links_json = '{\"issues\": {}, \"more\": false}'",
        ] {
            assert!(conn.execute(sql, []).is_err(), "accepted: {sql}");
        }
    }
}

/// NEX-89: workflows that wait for a maintainer's approval, per head.
mod waiting {
    use super::*;
    use crate::ci::CiNow;
    use crate::provider::Waiting;

    const NOW: i64 = 1_000_000;
    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn row(ci: Option<CiState>) -> PrRecord {
        with_ci(pr(1, 1, "a", 10), ci, None)
    }

    fn read(head: &str, ci: Option<CiState>, waiting: Option<u64>) -> Waiting {
        Waiting {
            node_id: "PR_1_1".into(),
            head_sha: head.into(),
            ci_state: ci,
            ci_known: true,
            waiting,
        }
    }

    async fn details(cache: &Cache) -> PrDetailsView {
        summary(cache, 1, 1).await.details.unwrap()
    }

    async fn due(cache: &Cache) -> Vec<String> {
        let due = cache.waiting_due("s".into(), 10).await.unwrap();
        due.into_iter().map(|d| d.node_id).collect()
    }

    /// NEX-310: the heads whose shown CI the read can change come first:
    /// passing, or no checks. A failing or pending rollup shows as it is,
    /// and an unknown one stays unknown.
    #[tokio::test]
    async fn the_heads_whose_ci_can_change_are_due_first() {
        let dir = Dir::new("waiting-order");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let states = [
            Some(CiState::Failure),
            Some(CiState::Success),
            Some(CiState::Pending),
            None,
            Some(CiState::Success),
        ];
        let mut prs: Vec<PrRecord> = states
            .into_iter()
            .enumerate()
            .map(|(i, ci)| with_ci(pr(1, 1 + i as u64, "a", 50 - i as i64), ci, None))
            .collect();
        let mut unknown = with_ci(pr(1, 6, "a", 60), None, None);
        unknown.details.as_mut().unwrap().ci_known = false;
        prs.push(unknown);
        cache
            .record_section_fetch(fetch("s", 100, true, prs))
            .await
            .unwrap();
        assert_eq!(
            due(&cache).await,
            ["PR_1_2", "PR_1_4", "PR_1_5", "PR_1_6", "PR_1_1", "PR_1_3"]
        );
    }

    #[tokio::test]
    async fn waiting_workflows_make_passing_expected_for_their_head_only() {
        let dir = Dir::new("waiting-head");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let success = Some(CiState::Success);
        cache
            .record_section_fetch(fetch("s", 100, true, vec![row(success)]))
            .await
            .unwrap();
        assert_eq!(due(&cache).await, ["PR_1_1"], "never read");
        cache
            .record_waiting(200, vec![read(A, success, Some(2))])
            .await
            .unwrap();
        let d = details(&cache).await;
        assert_eq!(d.ci(NOW), CiNow::Known(Some(CiState::Expected)));
        assert_eq!(d.host_differs(), Some(success));
        assert_eq!(due(&cache).await, ["PR_1_1"], "still waiting");

        // Approved: none wait.
        cache
            .record_waiting(300, vec![read(A, success, Some(0))])
            .await
            .unwrap();
        let d = details(&cache).await;
        assert_eq!(d.ci(NOW), CiNow::Known(success));
        assert_eq!(d.host_differs(), None);
        assert!(due(&cache).await.is_empty());

        // An older read never replaces a newer one.
        cache
            .record_waiting(250, vec![read(A, success, Some(5))])
            .await
            .unwrap();
        assert_eq!(details(&cache).await.waiting, Some(0));

        // A new head: the old count does not apply, and it is due again.
        let mut moved = row(success);
        moved.details.as_mut().unwrap().head_sha = Some("b".repeat(40));
        cache
            .record_section_fetch(fetch("s", 400, true, vec![moved]))
            .await
            .unwrap();
        assert_eq!(details(&cache).await.waiting, None);
        assert_eq!(due(&cache).await, ["PR_1_1"]);
    }

    /// A read right after a push can come before GitHub made the suites:
    /// a new rollup makes the head due again.
    #[tokio::test]
    async fn a_new_rollup_makes_a_head_due_again() {
        let dir = Dir::new("waiting-rollup");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![row(None)]))
            .await
            .unwrap();
        cache
            .record_waiting(200, vec![read(A, None, Some(0))])
            .await
            .unwrap();
        assert!(due(&cache).await.is_empty());
        cache
            .record_section_fetch(fetch("s", 300, true, vec![row(Some(CiState::Pending))]))
            .await
            .unwrap();
        assert_eq!(due(&cache).await, ["PR_1_1"]);
    }

    /// Only "passing" and "no checks" become "expected"; a failure or a
    /// run stays what it is. With no count, passing is not known (#658),
    /// and the head is not due again: the next read counts no more.
    #[tokio::test]
    async fn waiting_changes_only_passing_and_no_checks() {
        let dir = Dir::new("waiting-states");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        for (i, (ci, waiting, want)) in [
            (None, Some(1), Some(CiState::Expected)),
            (Some(CiState::Failure), Some(1), Some(CiState::Failure)),
            (Some(CiState::Pending), Some(1), Some(CiState::Pending)),
            (Some(CiState::Failure), None, Some(CiState::Failure)),
        ]
        .into_iter()
        .enumerate()
        {
            let at = 100 * (i as i64 + 1);
            cache
                .record_section_fetch(fetch("s", at, true, vec![row(ci)]))
                .await
                .unwrap();
            cache
                .record_waiting(at + 1, vec![read(A, ci, waiting)])
                .await
                .unwrap();
            assert_eq!(details(&cache).await.ci(NOW), CiNow::Known(want), "{ci:?}");
        }
        let success = Some(CiState::Success);
        cache
            .record_section_fetch(fetch("s", 900, true, vec![row(success)]))
            .await
            .unwrap();
        cache
            .record_waiting(901, vec![read(A, success, None)])
            .await
            .unwrap();
        assert_eq!(
            details(&cache).await.ci(NOW),
            CiNow::Unknown(crate::ci::Why::NotCounted)
        );
        assert!(due(&cache).await.is_empty());
    }

    /// The PR detail reads the waiting workflows too, for its head, with
    /// the list's rollup.
    #[tokio::test]
    async fn the_detail_stores_waiting_workflows() {
        let dir = Dir::new("waiting-detail");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let mut d = detail(vec![], vec![]);
        d.pr = row(Some(CiState::Success));
        d.waiting = Some(Some(1));
        cache.record_pr_detail(100, d).await.unwrap();
        assert_eq!(
            details(&cache).await.ci(NOW),
            CiNow::Known(Some(CiState::Expected))
        );
    }

    /// #658: a row says "not checked" until a read answered for its head
    /// and the rollup it shows, also for another process that reads the
    /// cache between the list and its checks.
    #[tokio::test]
    async fn a_passing_row_is_not_checked_until_a_read_answers() {
        use crate::ci::Why;
        let dir = Dir::new("waiting-unchecked");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let other = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let unchecked = CiNow::Unknown(Why::NotChecked);
        let success = Some(CiState::Success);
        let pending = Some(CiState::Pending);
        let list = async |at, ci| {
            cache
                .record_section_fetch(fetch("s", at, true, vec![row(ci)]))
                .await
                .unwrap();
        };
        let check = async |at, ci| {
            cache
                .record_waiting(at, vec![read(A, ci, Some(0))])
                .await
                .unwrap();
        };
        for (at, ci) in [(50, None), (100, success)] {
            list(at, ci).await;
            assert_eq!(details(&other).await.ci(NOW), unchecked, "{ci:?}");
        }
        check(200, success).await;
        assert_eq!(details(&other).await.ci(NOW), CiNow::Known(success));
        // The same rollup again keeps the answer.
        list(300, success).await;
        assert_eq!(details(&other).await.ci(NOW), CiNow::Known(success));
        // A check that found the CI running is older than "passing": a
        // read right after a push can come before GitHub made the suites.
        check(350, pending).await;
        list(400, pending).await;
        assert_eq!(details(&other).await.ci(NOW), CiNow::Known(pending));
        list(500, success).await;
        assert_eq!(details(&other).await.ci(NOW), unchecked);
        assert_eq!(due(&cache).await, ["PR_1_1"]);
        // A newer check that found the CI running answers nothing: the
        // workflow that waited was just approved, and did not run yet.
        check(600, pending).await;
        assert_eq!(details(&other).await.ci(NOW), unchecked);
        assert_eq!(due(&cache).await, ["PR_1_1"]);
        // So does one that found no rollup: the list saw one.
        check(700, None).await;
        assert_eq!(details(&other).await.ci(NOW), unchecked);
        assert_eq!(due(&cache).await, ["PR_1_1"]);
        check(800, success).await;
        assert_eq!(details(&other).await.ci(NOW), CiNow::Known(success));
        assert!(due(&cache).await.is_empty());
    }

    /// #658 review: a head the host does not answer for is not counted, for
    /// that head and rollup; a row whose head moved keeps what it has. An
    /// answer with no suites (`waiting` not read) stores nothing.
    #[tokio::test]
    async fn a_head_the_host_never_answers_for_is_not_counted() {
        let dir = Dir::new("waiting-uncounted");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let success = Some(CiState::Success);
        cache
            .record_section_fetch(fetch("s", 100, true, vec![row(success)]))
            .await
            .unwrap();
        let mut d = detail(vec![], vec![]);
        d.pr = row(success);
        d.waiting = None;
        cache.record_pr_detail(150, d).await.unwrap();
        let unchecked = CiNow::Unknown(crate::ci::Why::NotChecked);
        assert_eq!(details(&cache).await.ci(NOW), unchecked, "not read");
        let uncounted = async |at: i64, head: &str| {
            let heads = vec![("PR_1_1".to_owned(), head.to_owned())];
            cache.record_waiting_uncounted(at, heads).await.unwrap();
            details(&cache).await.ci(NOW)
        };
        assert_eq!(
            uncounted(200, &"b".repeat(40)).await,
            unchecked,
            "another head"
        );
        assert_eq!(due(&cache).await, ["PR_1_1"]);
        assert_eq!(
            uncounted(200, A).await,
            CiNow::Unknown(crate::ci::Why::NotCounted)
        );
        assert!(due(&cache).await.is_empty());
        let answered = read(A, success, Some(0));
        cache.record_waiting(210, vec![answered]).await.unwrap();
        // Nor one that tells something of this head and rollup: here none
        // wait, then two do. A row that waits stays so, and its gate.
        assert_eq!(uncounted(230, A).await, CiNow::Known(success));
        let two = read(A, success, Some(2));
        cache.record_waiting(215, vec![two]).await.unwrap();
        assert_eq!(
            uncounted(230, A).await,
            CiNow::Known(Some(CiState::Expected)),
            "same head"
        );
        assert_eq!(details(&cache).await.waiting, Some(2));
        assert_eq!(due(&cache).await, ["PR_1_1"], "asked again");
        let none = read(A, success, Some(0));
        cache.record_waiting(218, vec![none]).await.unwrap();
        let moved = vec![("PR_1_1".to_owned(), "b".repeat(40))];
        cache.record_waiting_uncounted(220, moved).await.unwrap();
        assert_eq!(
            details(&cache).await.ci(NOW),
            CiNow::Known(success),
            "an answer for another head replaces nothing"
        );
        let running = Some(CiState::Pending);
        cache
            .record_section_fetch(fetch("s", 400, true, vec![row(running)]))
            .await
            .unwrap();
        assert_eq!(due(&cache).await, ["PR_1_1"], "another rollup");
    }

    /// #658: GitHub deletes old CI (NEX-75). The row keeps the state it
    /// saw, the check finds no rollup: the check answers, so the row is
    /// not "not checked" for ever, and no sync asks again.
    #[tokio::test]
    async fn a_head_whose_ci_history_is_gone_settles() {
        let dir = Dir::new("waiting-expired");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let success = Some(CiState::Success);
        for (at, ci) in [(100, success), (200, None)] {
            cache
                .record_section_fetch(fetch("s", at, true, vec![row(ci)]))
                .await
                .unwrap();
        }
        assert_eq!(due(&cache).await, ["PR_1_1"]);
        // One from before the state was seen: right after the push.
        cache
            .record_waiting(50, vec![read(A, None, Some(0))])
            .await
            .unwrap();
        assert_eq!(due(&cache).await, ["PR_1_1"]);
        // One that found the CI running: GitHub gives a rollup again.
        let running = read(A, Some(CiState::Pending), Some(0));
        cache.record_waiting(250, vec![running]).await.unwrap();
        assert_eq!(
            details(&cache).await.ci(NOW),
            CiNow::Unknown(crate::ci::Why::NotChecked)
        );
        assert_eq!(due(&cache).await, ["PR_1_1"]);
        cache
            .record_waiting(300, vec![read(A, None, Some(0))])
            .await
            .unwrap();
        assert_eq!(details(&cache).await.ci(NOW), CiNow::Known(success));
        assert!(due(&cache).await.is_empty());
    }

    /// The heads that still wait are read in turn, the one not read for
    /// the longest first: more of them than one sync reads starve none
    /// (#658).
    #[tokio::test]
    async fn heads_that_wait_are_due_in_turn() {
        let dir = Dir::new("waiting-turn");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let success = Some(CiState::Success);
        let prs = (1..=3)
            .map(|n| with_ci(pr(1, n, "a", 10 * n as i64), success, None))
            .collect();
        cache
            .record_section_fetch(fetch("s", 100, true, prs))
            .await
            .unwrap();
        for (at, n) in [(300, 3), (200, 2), (400, 1)] {
            let mut r = read(A, success, Some(1));
            r.node_id = format!("PR_1_{n}");
            cache.record_waiting(at, vec![r]).await.unwrap();
        }
        assert_eq!(due(&cache).await, ["PR_1_2", "PR_1_3", "PR_1_1"]);
    }

    /// PRs outside the section are never due. A closed PR is, only while
    /// its passing or missing CI shows as "not checked" (#658).
    #[tokio::test]
    async fn only_section_rows_are_due() {
        let dir = Dir::new("waiting-due");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let mut closed = row(None);
        closed.state = PrState::Merged;
        cache
            .record_section_fetch(fetch("s", 100, true, vec![closed]))
            .await
            .unwrap();
        cache
            .record_section_fetch(fetch("other", 100, true, vec![pr(1, 2, "b", 10)]))
            .await
            .unwrap();
        assert_eq!(due(&cache).await, ["PR_1_1"]);
        cache
            .record_waiting(200, vec![read(A, None, Some(1))])
            .await
            .unwrap();
        assert!(due(&cache).await.is_empty(), "closed: read once");
    }

    #[tokio::test]
    async fn the_schema_rejects_a_count_without_its_head() {
        let dir = Dir::new("waiting-schema");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![row(None)]))
            .await
            .unwrap();
        let conn = Connection::open(cache.path()).unwrap();
        let set = |cols: &str| format!("UPDATE pull_requests SET {cols}");
        for bad in [
            set("waiting_count = 1"),
            set("waiting_head = 'main', waiting_rollup = 'none', waiting_at_ms = 1"),
            set(&format!(
                "waiting_head = '{A}', waiting_rollup = 'passing', waiting_at_ms = 1"
            )),
            set(&format!(
                "waiting_head = '{A}', waiting_count = -1, waiting_rollup = 'none', \
                 waiting_at_ms = 1"
            )),
            set(&format!("waiting_head = '{A}', waiting_rollup = 'none'")),
        ] {
            assert!(conn.execute_batch(&bad).is_err(), "{bad}");
        }
    }
}

/// NEX-79: the merge facts of a detail round-trip; a snapshot without them
/// reads as not asked, never as "nothing blocks".
#[tokio::test]
async fn merge_facts_round_trip() {
    use crate::merge::{BaseRules, MergeFacts, QueueEntry, RequiredCheck, Source};
    let dir = Dir::new("merge-facts");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_pr_detail(100, detail(vec![], vec![]))
        .await
        .unwrap();
    assert_eq!(stored(&cache).await.merge, None);
    let facts = MergeFacts {
        below: None,
        state: Some("BLOCKED".into()),
        mergeable: Some("MERGEABLE".into()),
        queue: Some(QueueEntry {
            position: 2,
            state: "QUEUED".into(),
            eta_secs: None,
        }),
        rules: Some(BaseRules {
            required_checks: vec!["build".into(), "cla".into()],
            checks: vec![
                RequiredCheck {
                    name: "build".into(),
                    source: Source::App(15368),
                },
                RequiredCheck {
                    name: "cla".into(),
                    source: Source::Any,
                },
            ],
            required_approvals: Some(1),
            threads_must_resolve: false,
            complete: true,
        }),
    };
    let mut d = detail(vec![], vec![]);
    d.merge = Some(facts.clone());
    cache.record_pr_detail(200, d).await.unwrap();
    assert_eq!(stored(&cache).await.merge, Some(facts));
    let conn = Connection::open(cache.path()).unwrap();
    for bad in ["'[]'", "'not json'"] {
        let sql = format!("UPDATE pr_detail_state SET merge_json = {bad}");
        assert!(conn.execute_batch(&sql).is_err(), "{bad}");
    }
}

/// NEX-112: after the clock steps back, a newer write still replaces a
/// repo's name and a re-run's state. Both upserts compared fetch times
/// without the clock-step margin, so the change waited for the clock.
#[tokio::test]
async fn after_a_clock_step_a_rename_and_a_rerun_still_land() {
    use crate::landed::{RepoLanded, WorkflowRun};
    const HOUR: i64 = 3_600_000;
    let t = 10 * HOUR;
    let back = t - HOUR;
    let dir = Dir::new("clock-step-upserts");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let read = |cache: &Cache, sql: &'static str| {
        let cache = cache.clone();
        async move {
            cache
                .call(move |c| {
                    c.query_row(sql, [], |r| r.get::<_, String>(0))
                        .map_err(|e| Error::cache("read", e))
                })
                .await
                .unwrap()
        }
    };
    let repo = |name: &str| RepoRecord {
        db_id: 1,
        node_id: "R_1".into(),
        full_name: name.into(),
        is_private: false,
    };
    cache.record_repo(repo("org/old"), t).await.unwrap();
    cache.record_repo(repo("org/new"), back).await.unwrap();
    assert_eq!(
        read(&cache, "SELECT full_name FROM repos WHERE repo_db_id = 1").await,
        "org/new"
    );
    // The same through a section fetch, which stores each PR's repo.
    let mut p = pr(1, 1, "a", 10);
    p.repo.full_name = "org/later".into();
    cache
        .record_section_fetch(fetch("s", t + HOUR, true, vec![p.clone()]))
        .await
        .unwrap();
    p.repo.full_name = "org/latest".into();
    cache
        .record_section_fetch(fetch("s", t, true, vec![p]))
        .await
        .unwrap();
    assert_eq!(
        read(&cache, "SELECT full_name FROM repos WHERE repo_db_id = 1").await,
        "org/latest"
    );

    // A re-run counts up the attempt (NEX-152).
    let landed = |status: &str, attempt: u32| RepoLanded {
        repo_db_id: 1,
        branch: None,
        commits: vec![],
        events: vec![],
        runs: vec![WorkflowRun {
            run_id: 9,
            workflow_id: 1,
            name: "ci".into(),
            event: "push".into(),
            head_sha: "e".repeat(40),
            status: status.into(),
            conclusion: None,
            attempt,
            created_at_ms: 1,
            started_at_ms: None,
            updated_at_ms: None,
        }],
        push: None,
        queue: None,
        runs_full: false,
        chain: None,
        releases: None,
        frontier: crate::landed::Frontier::Keep,
        chain_below: None,
        sizes: Vec::new(),
        closes: Default::default(),
        run_facts: Default::default(),
        rollups: Default::default(),
    };
    cache
        .record_landed(landed("completed", 1), t, t)
        .await
        .unwrap();
    cache
        .record_landed(landed("in_progress", 2), back, back)
        .await
        .unwrap();
    assert_eq!(
        read(&cache, "SELECT status FROM workflow_runs WHERE run_id = 9").await,
        "in_progress",
        "the re-run's new state lands"
    );
}

/// The stored run 9 and where the push list stands (NEX-152).
type RunAndList = (String, Option<String>, i64, Option<String>, Option<i64>);

async fn run_and_list(cache: &Cache) -> RunAndList {
    cache
        .call(|c| {
            c.query_row(
                "SELECT w.status, w.conclusion, w.attempt, s.push_etag, s.runs_full_ms
                 FROM workflow_runs w, landed_sync s WHERE w.run_id = 9",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .map_err(|e| Error::cache("read", e))
        })
        .await
        .unwrap()
}

fn one_run(status: &str, conclusion: Option<&str>, attempt: u32) -> crate::landed::WorkflowRun {
    crate::landed::WorkflowRun {
        run_id: 9,
        workflow_id: 1,
        name: "ci".into(),
        event: "push".into(),
        head_sha: "e".repeat(40),
        status: status.into(),
        conclusion: conclusion.map(str::to_owned),
        attempt,
        created_at_ms: 5_000,
        started_at_ms: None,
        updated_at_ms: None,
    }
}

fn runs_landed(runs: Vec<crate::landed::WorkflowRun>, etag: &str) -> crate::landed::RepoLanded {
    crate::landed::RepoLanded {
        repo_db_id: 1,
        branch: Some("main".into()),
        commits: vec![],
        events: vec![],
        runs,
        push: Some(crate::landed::RunsRead {
            etag: Some(etag.into()),
            since_ms: Some(1_000),
        }),
        queue: None,
        runs_full: false,
        chain: None,
        releases: None,
        frontier: crate::landed::Frontier::Keep,
        chain_below: None,
        sizes: Vec::new(),
        closes: Default::default(),
        run_facts: Default::default(),
        rollups: Default::default(),
    }
}

/// NEX-222: a full re-read of the runs lists every 15 minutes (NEX-91)
/// writes only runs that changed: an unchanged one counted as written,
/// made `landed=` count every run read and woke the feeds for nothing.
/// A change still lands.
#[tokio::test]
async fn an_unchanged_run_counts_as_no_write() {
    let t = 10 * 3_600_000;
    let dir = Dir::new("runs-unchanged");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let repo = RepoRecord {
        db_id: 1,
        node_id: "R_1".into(),
        full_name: "org/app".into(),
        is_private: false,
    };
    cache.record_repo(repo, t).await.unwrap();
    let write = async |run: crate::landed::WorkflowRun, at: i64| {
        cache
            .record_landed(runs_landed(vec![run], "E"), at, at)
            .await
            .unwrap()
    };
    let green = one_run("completed", Some("success"), 1);
    assert_eq!(write(green.clone(), t).await, 1, "new");
    assert_eq!(write(green.clone(), t + 1).await, 0, "the same run");
    let mut later = green.clone();
    later.updated_at_ms = Some(9_000);
    assert_eq!(write(later, t + 2).await, 1, "a new time");
    assert_eq!(
        write(one_run("in_progress", None, 2), t + 3).await,
        1,
        "a re-run"
    );
}

/// NEX-152: GitHub's runs list can answer from an old copy. A run that
/// ended keeps its result against any other state of the same attempt,
/// and an older attempt never lands. A re-run counts up the attempt, so
/// it still lands, and so does its end.
#[tokio::test]
async fn a_run_state_never_goes_back() {
    let t = 10 * 3_600_000;
    let dir = Dir::new("runs-never-go-back");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let repo = RepoRecord {
        db_id: 1,
        node_id: "R_1".into(),
        full_name: "org/app".into(),
        is_private: false,
    };
    cache.record_repo(repo, t).await.unwrap();
    let mut at = t;
    let mut write = async |status: &str, conclusion: Option<&str>, attempt: u32| {
        at += 1;
        let l = runs_landed(vec![one_run(status, conclusion, attempt)], "E");
        cache.record_landed(l, at, at).await.unwrap();
        let (status, conclusion, attempt, ..) = run_and_list(&cache).await;
        (status, conclusion, attempt)
    };
    let done = |c: &str, a: i64| ("completed".to_owned(), Some(c.to_owned()), a);
    assert_eq!(
        write("completed", Some("success"), 1).await,
        done("success", 1)
    );
    assert_eq!(
        write("in_progress", None, 1).await,
        done("success", 1),
        "an old copy: the run had not ended"
    );
    assert_eq!(
        write("completed", Some("failure"), 1).await,
        done("success", 1),
        "an attempt ends once"
    );
    assert_eq!(
        write("completed", Some("success"), 1).await,
        done("success", 1)
    );
    assert_eq!(
        write("in_progress", None, 2).await,
        ("in_progress".to_owned(), None, 2),
        "a re-run lands"
    );
    assert_eq!(
        write("completed", Some("failure"), 1).await,
        ("in_progress".to_owned(), None, 2),
        "an older attempt never lands"
    );
    assert_eq!(
        write("completed", Some("failure"), 2).await,
        done("failure", 2)
    );
}

/// NEX-152: a runs list whose newest run is older than the newest stored
/// one is an old copy of the list. The stored runs, the list's ETag and
/// its completeness stay, and the repo does not count as synced now. The
/// next current answer clears it.
#[tokio::test]
async fn an_old_copy_of_the_runs_list_changes_nothing() {
    let t = 10 * 3_600_000;
    let dir = Dir::new("runs-old-copy");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let repo = RepoRecord {
        db_id: 1,
        node_id: "R_1".into(),
        full_name: "org/app".into(),
        is_private: false,
    };
    cache.record_repo(repo, t).await.unwrap();
    let older = |id: u64| crate::landed::WorkflowRun {
        run_id: id,
        created_at_ms: 2_000,
        ..one_run("in_progress", None, 1)
    };
    let sync = || {
        cache.call(|c| {
            c.query_row(
                "SELECT last_success_ms, last_error FROM landed_sync",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .map_err(|e| Error::cache("read", e))
        })
    };
    let mut first = runs_landed(
        vec![one_run("completed", Some("success"), 1), older(8)],
        "A",
    );
    first.runs_full = true;
    cache.record_landed(first, t, t).await.unwrap();
    let good = run_and_list(&cache).await;
    assert_eq!(good.3.as_deref(), Some("A"));
    assert_eq!(good.4, Some(t));
    let count = || {
        cache.call(|c| {
            c.query_row(
                "SELECT count(*), sum(status = 'completed') FROM workflow_runs",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .map_err(|e| Error::cache("read", e))
        })
    };
    let rows = count().await.unwrap();

    // The copy lists only older runs, one of them new to the cache, and
    // the stored run 8 still running; or it lists nothing at all.
    for runs in [vec![older(7), older(8)], vec![]] {
        let mut copy = runs_landed(runs, "OLD");
        copy.runs_full = true;
        cache.record_landed(copy, t + 1, t + 1).await.unwrap();
        assert_eq!(run_and_list(&cache).await, good);
        assert_eq!(count().await.unwrap(), rows, "no row is added");
        assert_eq!(
            sync().await.unwrap(),
            (t, Some(crate::cache::write::OLD_COPY.to_owned()))
        );
    }

    // A current answer: its newest run is the stored one.
    let mut current = runs_landed(vec![one_run("completed", Some("success"), 1)], "B");
    current.runs_full = true;
    cache.record_landed(current, t + 2, t + 2).await.unwrap();
    let now = run_and_list(&cache).await;
    assert_eq!((now.3.as_deref(), now.4), (Some("B"), Some(t + 2)));
    assert_eq!(sync().await.unwrap(), (t + 2, None));
}

/// NEX-117: after the clock steps back, a failed sync still shows its
/// error, and a later good sync clears it. Both writes compared start times
/// without the clock-step margin: the failure counted as older news than
/// the success before the step, and the error outlived the success after
/// it. Found by the model test (NEX-92).
#[tokio::test]
async fn after_a_clock_step_a_failure_shows_and_a_success_clears_it() {
    const MIN: i64 = 60_000;
    let t = 600 * MIN;
    let dir = Dir::new("clock-step-errors");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let error = |cache: Cache| async move {
        let view = cache.section("s".into(), 10).await.unwrap();
        view.sync.unwrap().last_error.map(|e| e.code)
    };
    let offline = Error::Network {
        host: "github.com".into(),
        message: "timed out".into(),
    };
    let rows = || vec![pr(1, 1, "a", 10)];
    cache
        .record_section_fetch(fetch("s", t, true, rows()))
        .await
        .unwrap();
    // The clock goes back 20 minutes; the next sync fails.
    cache
        .record_section_failure("s".into(), t - 20 * MIN, &offline, None)
        .await
        .unwrap();
    assert_eq!(error(cache.clone()).await.as_deref(), Some("network"));
    // A good sync after it clears it; the next one fails again.
    cache
        .record_section_fetch(fetch("s", t + 5 * MIN, true, rows()))
        .await
        .unwrap();
    assert_eq!(
        error(cache.clone()).await,
        None,
        "a newer success clears it"
    );
    cache
        .record_section_failure("s".into(), t + 6 * MIN, &offline, None)
        .await
        .unwrap();
    assert_eq!(error(cache.clone()).await.as_deref(), Some("network"));
    // The clock goes back an hour; the next sync succeeds.
    cache
        .record_section_fetch(fetch("s", t - 54 * MIN, true, rows()))
        .await
        .unwrap();
    assert_eq!(
        error(cache.clone()).await,
        None,
        "the success after the step clears it"
    );
}

/// NEX-91 (G3): after the clock steps back (a VM resumes, a wrong clock is
/// corrected), stored times lie in the future. A fetch that starts now is
/// still the newest news: it is stored, and the section's age moves.
#[tokio::test]
async fn a_backward_clock_step_does_not_freeze_the_cache() {
    const HOUR: i64 = 3_600_000;
    let t = 10 * HOUR;
    let dir = Dir::new("clock-step");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", t, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    let mut d = detail(vec![check("run:1", "FAILURE")], vec![]);
    cache.record_pr_detail(t, d.clone()).await.unwrap();
    assert!(
        cache
            .claim_sync("s".into(), t, t + 60_000, false)
            .await
            .unwrap()
    );

    // The clock stepped back one hour.
    let back = t - HOUR;
    // A claim an hour ahead is from before the step: not a slot to wait for.
    assert!(
        cache
            .claim_sync("s".into(), back, back + 60_000, false)
            .await
            .unwrap()
    );
    let r = cache
        .record_section_fetch(fetch(
            "s",
            back,
            true,
            vec![pr(1, 1, "a", 10), pr(1, 2, "b", 11)],
        ))
        .await
        .unwrap();
    assert!(!r.outdated, "the fetch that runs now is not old news");
    assert_eq!(keys(&cache, "s").await, vec![(1, 2), (1, 1)]);
    let state = cache.schedule_state("s".into()).await.unwrap();
    assert_eq!(
        state.last_attempt_at_ms,
        Some(back),
        "the time moves back too"
    );
    d.checks = vec![check("run:2", "SUCCESS")];
    cache.record_pr_detail(back, d).await.unwrap();
    assert_eq!(stored(&cache).await.checks[0].key, "run:2");

    // A fetch that is only a little older is still old news.
    let r = cache
        .record_section_fetch(fetch("s", back - 60_000, true, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    assert!(r.outdated);
}

/// NEX-91 (G2): a row an incomplete sync did not see stays, and says when
/// a sync last saw it.
#[tokio::test]
async fn the_list_says_when_a_sync_last_saw_each_row() {
    let dir = Dir::new("seen-rows");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch(
            "s",
            100,
            true,
            vec![pr(1, 1, "a", 10), pr(1, 2, "b", 11)],
        ))
        .await
        .unwrap();
    cache
        .record_section_fetch(fetch("s", 200, false, vec![pr(1, 1, "a", 10)]))
        .await
        .unwrap();
    let view = cache.section("s".into(), 10).await.unwrap();
    let seen: Vec<(u64, Option<i64>)> = view.prs.iter().map(|p| (p.id.number, p.seen_ms)).collect();
    assert_eq!(seen, [(2, Some(100)), (1, Some(200))]);
    assert_eq!(view.sync.unwrap().last_synced_at_ms, Some(200));
    assert_eq!(summary(&cache, 1, 1).await.seen_ms, None, "outside a list");
}

/// NEX-103: a section's last successful sync keeps when it ended. A clock
/// step inside the fetch cannot end it before it began; the schema
/// refuses such a row.
#[tokio::test]
async fn a_sync_keeps_when_it_ended() {
    let dir = Dir::new("sync-end-stored");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut f = fetch("s", 1_000, true, vec![pr(1, 1, "a", 10)]);
    f.finished_ms = 91_000;
    cache.record_section_fetch(f).await.unwrap();
    let s = cache.section("s".into(), 10).await.unwrap().sync.unwrap();
    assert_eq!(
        (s.last_synced_at_ms, s.last_synced_end_ms),
        (Some(1_000), Some(91_000))
    );
    let mut f = fetch("s", 200_000, true, vec![pr(1, 1, "a", 10)]);
    f.finished_ms = 150_000;
    cache.record_section_fetch(f).await.unwrap();
    let s = cache.section("s".into(), 10).await.unwrap().sync.unwrap();
    assert_eq!(s.last_synced_end_ms, Some(200_000));
    let conn = Connection::open(cache.path()).unwrap();
    assert!(
        conn.execute_batch("UPDATE sync_state SET last_synced_end_ms = 5")
            .is_err()
    );
}

/// NEX-83: the bytes of the cache file and its WAL, to search for text.
fn file_bytes(cache: &Cache) -> Vec<u8> {
    let path = cache.path().to_owned();
    let mut all = std::fs::read(&path).unwrap();
    let mut wal = path.into_os_string();
    wal.push("-wal");
    all.extend(std::fs::read(wal).unwrap_or_default());
    all
}

fn holds(bytes: &[u8], word: &str) -> bool {
    bytes.windows(word.len()).any(|w| w == word.as_bytes())
}

/// NEX-83: retention means the text is gone. A pruned PR's title and body
/// leave the file, the WAL and the full-text index, not only the rows.
#[tokio::test]
async fn pruned_text_leaves_the_file() {
    for daily in [false, true] {
        let dir = Dir::new(if daily {
            "secure-delete-daily"
        } else {
            "secure-delete"
        });
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let day = 24 * 60 * 60 * 1000;
        let mut secret = pr(1, 3, "zqxjkvtitleword", 3);
        secret.body = "wvbnmqbodyword".into();
        cache
            .record_section_fetch(fetch("s", 0, true, vec![pr(1, 1, "a", 1), secret]))
            .await
            .unwrap();
        cache
            .record_section_fetch(fetch("s", 1, true, vec![pr(1, 1, "a", 1)]))
            .await
            .unwrap();
        let before = file_bytes(&cache);
        assert!(
            holds(&before, "zqxjkvtitleword"),
            "the test sees stored text"
        );
        if daily {
            assert_eq!(
                cache
                    .prune_if_due(31 * day, vec!["s".into()])
                    .await
                    .unwrap(),
                Some(1)
            );
        } else {
            assert_eq!(cache.prune(31 * day, vec!["s".into()]).await.unwrap(), 1);
        }
        let after = file_bytes(&cache);
        for word in ["zqxjkvtitleword", "wvbnmqbodyword"] {
            assert!(!holds(&after, word), "`{word}` is still in the file");
        }
        // NEX-32: the trigram index holds three characters at a time.
        assert!(holds(&before, "zqx"), "the test sees a trigram");
        for trigram in ["zqx", "wvb"] {
            assert!(!holds(&after, trigram), "`{trigram}` is still in the file");
        }
    }
}

/// NEX-83: the WAL shrinks back after checkpoints instead of staying at
/// its largest size.
#[tokio::test]
async fn the_wal_stays_bounded() {
    let dir = Dir::new("wal-bound");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut wal = cache.path().to_owned().into_os_string();
    wal.push("-wal");
    let mut largest = 0;
    for round in 0..3 {
        let prs: Vec<PrRecord> = (1..=2_000)
            .map(|n| {
                let mut p = pr(
                    1 + n % 40,
                    n,
                    &format!("title {round}"),
                    round * 10 + n as i64,
                );
                p.body = "x".repeat(2_000);
                p
            })
            .collect();
        cache
            .record_section_fetch(fetch("s", round * 1_000, true, prs))
            .await
            .unwrap();
        largest = largest.max(std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0));
    }
    let end = std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0);
    assert!(
        end <= crate::cache::WAL_LIMIT_BYTES,
        "the WAL is {end} bytes after the writes (largest {largest})"
    );
}

/// #416: the WAL gate is fair. Once the writer waits to empty the WAL, a
/// read that comes after it waits behind it: with std's lock, the reader
/// thread took the gate back between jobs and kept the writer, and every
/// write queued behind it, out for seconds.
#[test]
fn a_writer_waiting_for_the_wal_gate_is_not_overtaken_by_reads() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let gate = WalGate::new(());
    let done = AtomicBool::new(false);
    let running = gate.blocking_read();
    std::thread::scope(|s| {
        s.spawn(|| {
            let _whole = gate.blocking_write();
            done.store(true, Ordering::SeqCst);
        });
        // A read gets in until the writer waits; then none does.
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while gate.try_read().is_ok() {
            assert!(Instant::now() < deadline, "the writer never waited");
            std::thread::yield_now();
        }
        drop(running);
        let _next = gate.blocking_read();
        assert!(done.load(Ordering::SeqCst), "a read overtook the writer");
    });
}

/// NEX-83: SQLite before 3.51.3 can corrupt a WAL database when two
/// connections write or checkpoint at once, as ngt's processes do.
#[test]
fn the_bundled_sqlite_is_safe() {
    let v = rusqlite::version_number();
    assert!(
        v >= 3_051_003,
        "SQLite {} is older than 3.51.3",
        rusqlite::version()
    );
}

/// NEX-83: when another process reads during a write, the WAL cannot be
/// emptied then; `journal_size_limit` shrinks it at the next write.
#[tokio::test]
async fn the_wal_shrinks_after_a_reader_held_it() {
    let dir = Dir::new("wal-reader");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut wal = cache.path().to_owned().into_os_string();
    wal.push("-wal");
    let big = |round: i64| -> Vec<PrRecord> {
        (1..=2_000)
            .map(|n| {
                let mut p = pr(
                    1 + n % 40,
                    n,
                    &format!("title {round}"),
                    round * 10 + n as i64,
                );
                p.body = "x".repeat(2_000);
                p
            })
            .collect()
    };
    // Another process reads: its open read keeps the WAL in use.
    let reader = Connection::open(cache.path()).unwrap();
    reader
        .execute_batch("BEGIN; SELECT count(*) FROM pull_requests;")
        .unwrap();
    cache
        .record_section_fetch(fetch("s", 1_000, true, big(1)))
        .await
        .unwrap();
    let held = std::fs::metadata(&wal).unwrap().len();
    assert!(
        held > crate::cache::WAL_LIMIT_BYTES,
        "the test needs a big WAL: {held}"
    );
    reader.execute_batch("COMMIT").unwrap();
    drop(reader);
    // Small writes that do not empty the WAL themselves: SQLite's own
    // checkpoint completes after the first, and the WAL resets and
    // shrinks at the second.
    cache.mark_opened(id(2, 1), 3_000).await.unwrap();
    cache.mark_opened(id(3, 2), 4_000).await.unwrap();
    let after = std::fs::metadata(&wal).unwrap().len();
    assert!(
        after <= crate::cache::WAL_LIMIT_BYTES,
        "the WAL is {after} bytes"
    );
}

/// NEX-31, NEX-162: the `:ci` board holds my PRs from `:next`'s author
/// search, whatever section is on screen: failing first, then running,
/// each group in the search's order, with each PR's stored checks; it
/// counts PRs whose CI is not known. A configured section's PRs are not
/// on it. Its branch part reads the landed rows of my world's repos.
#[tokio::test]
async fn the_ci_board_reads_my_prs_and_my_worlds_branches() {
    use crate::landed::{EventState, LandedCommit, PrLink, RepoLanded, WorkflowRun};
    let dir = Dir::new("ci-board");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_pr_detail(50, detail(vec![check("run:1", "FAILURE")], vec![]))
        .await
        .unwrap();
    let mine = crate::next::Source::Mine.section().key;
    let prs = vec![
        with_ci(pr(1, 1, "a", 100), Some(CiState::Failure), None),
        with_ci(pr(1, 2, "b", 500), Some(CiState::Pending), None),
        with_ci(pr(1, 3, "c", 400), Some(CiState::Success), None),
        pr(1, 4, "d", 600),
        with_ci(pr(1, 5, "e", 300), Some(CiState::Error), None),
        // #658: passing, and not checked for workflows that wait.
        with_ci(pr(1, 6, "f", 200), Some(CiState::Success), None),
    ];
    let checked = crate::provider::Waiting {
        node_id: "PR_1_3".into(),
        head_sha: "a".repeat(40),
        ci_state: Some(CiState::Success),
        ci_known: true,
        waiting: Some(0),
    };
    cache
        .record_section_fetch(fetch(&mine, 100, true, prs))
        .await
        .unwrap();
    cache.record_waiting(100, vec![checked]).await.unwrap();
    // Another section's failing PR is not mine.
    cache
        .record_section_fetch(fetch(
            "s",
            100,
            true,
            vec![with_ci(pr(1, 9, "z", 900), Some(CiState::Failure), None)],
        ))
        .await
        .unwrap();
    // Repo 1's default branch: one landed commit whose CI failed.
    let at = 1_000_000;
    cache
        .record_repo_events(
            crate::events::RepoEvents {
                repo_db_id: 1,
                events: vec![crate::events::EventRecord {
                    key: "activity:1".into(),
                    repo_db_id: 1,
                    kind: "push".into(),
                    git_ref: "refs/heads/main".into(),
                    before_oid: Some("0".repeat(40)),
                    after_oid: Some("b".repeat(40)),
                    actor_login: None,
                    actor_db_id: None,
                    actor_kind: ngt_proto::AuthorKind::Unknown,
                    occurred_at: "2026-01-01T00:00:00Z".into(),
                    occurred_at_ms: at,
                }],
                etag: None,
                complete_since_ms: Some(0),
                not_modified: false,
                older_cursor: None,
            },
            at,
            at,
        )
        .await
        .unwrap();
    cache
        .record_landed(
            RepoLanded {
                repo_db_id: 1,
                branch: Some("main".into()),
                commits: vec![LandedCommit {
                    oid: "b".repeat(40),
                    event_key: "activity:1".into(),
                    position: 0,
                    headline: "Land".into(),
                    author_login: None,
                    pr: PrLink::None,
                    pr_facts: None,
                    reverts: None,
                }],
                events: vec![("activity:1".into(), EventState::Done)],
                runs: vec![WorkflowRun {
                    run_id: 7,
                    workflow_id: 1,
                    name: "ci".into(),
                    event: "push".into(),
                    head_sha: "b".repeat(40),
                    status: "completed".into(),
                    conclusion: Some("failure".into()),
                    attempt: 1,
                    created_at_ms: at + 1,
                    started_at_ms: None,
                    updated_at_ms: None,
                }],
                push: None,
                queue: None,
                runs_full: false,
                chain: None,
                releases: None,
                frontier: crate::landed::Frontier::Keep,
                chain_below: None,
                sizes: Vec::new(),
                closes: Default::default(),
                run_facts: Default::default(),
                rollups: Default::default(),
            },
            at + 10,
            at + 10,
        )
        .await
        .unwrap();
    let board = cache
        .ci_board(vec![1, 2], None, 100, at + 20)
        .await
        .unwrap();
    let rows: Vec<(u64, CiState, bool)> = board
        .mine
        .iter()
        .map(|r| (r.pr.id.number, r.ci, r.detail.is_some()))
        .collect();
    assert_eq!(
        rows,
        [
            (5, CiState::Error, false),
            (1, CiState::Failure, true),
            (2, CiState::Pending, false),
        ]
    );
    assert_eq!((board.mine_total, board.mine_unknown), (6, 2));
    assert_eq!(board.mine_sync.unwrap().last_synced_at_ms, Some(100));
    let checks = &board.mine[1].detail.as_ref().unwrap().checks;
    assert_eq!(checks[0].conclusion.as_deref(), Some("FAILURE"));
    // Repo 2 never synced: no age for the branches.
    assert_eq!(board.branches, 1);
    assert_eq!(board.landed_synced_at_ms, None);
    assert_eq!(board.red.len(), 1);
    assert_eq!(board.red[0].tip.oid, "b".repeat(40));
    // NEX-403: each branch says how old its row is.
    assert_eq!(
        board.branch_synced_at_ms.get(&board.red[0].tip.repo),
        Some(&Some(at + 10))
    );
    // NEX-268: with the commit it is red at.
    let mains = cache.red_mains(vec![1, 2], at + 20).await.unwrap();
    let repo = &board.red[0].tip.repo;
    assert_eq!(mains.red_tips.get(repo), Some(&"b".repeat(40)));
    // NEX-292: the top line's read says what the board says.
    assert_eq!(
        cache.red_mains(vec![1, 2], at + 20).await.unwrap().red,
        board
            .red
            .iter()
            .map(|b| crate::ci::RedMain::of(b, Some(at + 10)))
            .collect::<Vec<_>>()
    );
    assert_eq!(cache.red_mains(vec![2], at + 20).await.unwrap().red, []);
    // NEX-406: repo 2 never synced; no sync failed yet.
    assert_eq!((board.failing_repos, board.unsynced_repos), (0, 1));
    // Repo 1's next sync fails: the board counts it as failing, keeps its
    // red branch, and gives the row the old sync's time, never a new one.
    cache
        .record_landed_failure(1, at + 30, "rate_limited".into())
        .await
        .unwrap();
    let failed = cache
        .ci_board(vec![1, 2], None, 100, at + 40)
        .await
        .unwrap();
    assert_eq!((failed.failing_repos, failed.unsynced_repos), (1, 1));
    assert_eq!(failed.red.len(), 1, "the good rows stay");
    assert_eq!(
        failed.branch_synced_at_ms.get(&failed.red[0].tip.repo),
        Some(&Some(at + 10))
    );
    // NEX-321: my PRs the TUI's scope hides are counted, not on the board.
    let scope = crate::scope::Scope::parse(None, "-org/repo1").unwrap();
    let scoped = cache
        .ci_board(vec![1, 2], Some(std::sync::Arc::new(scope)), 100, at + 20)
        .await
        .unwrap();
    assert!(scoped.mine.is_empty(), "{:?}", scoped.mine);
    assert_eq!((scoped.mine_total, scoped.mine_outside), (0, 6));
}

/// NEX-32: local search over titles and bodies.
mod search {
    use super::*;

    fn titled(number: u64, title: &str, body: &str, updated: i64) -> PrRecord {
        let mut p = pr(1, number, title, updated);
        p.body = body.into();
        p
    }

    async fn cache_with(name: &str, prs: Vec<PrRecord>) -> (Dir, Cache) {
        let dir = Dir::new(name);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, prs))
            .await
            .unwrap();
        (dir, cache)
    }

    async fn numbers(cache: &Cache, q: &str) -> Vec<u64> {
        cache
            .search(q.into(), 50)
            .await
            .unwrap()
            .hits
            .iter()
            .map(|h| h.pr.id.number)
            .collect()
    }

    /// Words split on `-` and `_`, prefixes, text inside a word, and
    /// terms under 3 characters: each finds what a reviewer means.
    #[tokio::test]
    async fn it_finds_words_prefixes_identifiers_and_text_inside_words() {
        let (_d, c) = cache_with(
            "search-find",
            vec![
                titled(1, "Fix refresh_token reuse", "", 10),
                titled(2, "Bump serde_json", "", 20),
                titled(3, "Speed up gh pr-list", "", 30),
                titled(4, "Rename accessToken", "", 40),
                titled(5, "Support codespaces", "", 50),
                titled(6, "Unrelated", "nothing here", 60),
            ],
        )
        .await;
        assert_eq!(numbers(&c, "refresh_token").await, [1]);
        assert_eq!(numbers(&c, "serde").await, [2]);
        assert_eq!(numbers(&c, "list").await, [3]);
        assert_eq!(numbers(&c, "pr-list").await, [3]);
        assert_eq!(numbers(&c, "gh").await, [3], "2 characters, as a word");
        assert_eq!(numbers(&c, "codespace").await, [5], "a prefix");
        // `token` is a word in #1 and text inside a word in #4: the word
        // hit ranks first.
        assert_eq!(numbers(&c, "token").await, [1, 4]);
        let found = c.search("token".into(), 50).await.unwrap();
        assert_eq!(
            found.hits.iter().map(|h| h.words).collect::<Vec<_>>(),
            [true, false]
        );
        assert_eq!(found.total, 2);
        assert_eq!(numbers(&c, "TOKEN").await, [1, 4], "any case");
    }

    /// A title hit outranks a body hit; every term must match; the total
    /// counts every match while the list stops at the limit.
    #[tokio::test]
    async fn titles_rank_first_and_every_term_must_match() {
        let (_d, c) = cache_with(
            "search-rank",
            vec![
                titled(1, "Session cleanup", "the token refresh path retries", 90),
                titled(2, "Token refresh race", "a fix", 10),
                titled(3, "Token parser", "no second word", 50),
            ],
        )
        .await;
        assert_eq!(numbers(&c, "token refresh").await, [2, 1]);
        let one = c.search("token".into(), 1).await.unwrap();
        assert_eq!((one.hits.len(), one.total), (1, 3));
        let hit = &c.search("refresh".into(), 50).await.unwrap().hits[1];
        assert_eq!(hit.pr.id.number, 1);
        assert_eq!(hit.field, Some(crate::search::Field::Body));
        let marked: Vec<_> = hit.snippet.parts.iter().filter(|p| p.hit).collect();
        assert_eq!(marked.len(), 1);
        assert_eq!(marked[0].text, "refresh");
    }

    /// FTS5 syntax typed by a user is text: never an error, never an
    /// operator.
    #[tokio::test]
    async fn odd_input_is_text_not_syntax() {
        let (_d, c) = cache_with(
            "search-odd",
            vec![
                titled(1, "Add --json flag", "say \"hi\" OR bye", 10),
                titled(2, "NEAR the title:field", "", 20),
            ],
        )
        .await;
        for q in [
            "",
            "   ",
            "\"",
            "\"\"",
            "*",
            "^",
            "--",
            "(",
            ")",
            "OR",
            "AND NOT",
            "NEAR(a b)",
            "title:x",
            "a:b",
            "'",
            "\\",
            "%",
            "_",
            "\u{0}",
            "🙂",
            "c++",
        ] {
            let r = c.search(q.into(), 50).await;
            assert!(r.is_ok(), "{q:?}: {r:?}");
        }
        assert_eq!(numbers(&c, "--json").await, [1]);
        assert_eq!(numbers(&c, "\"hi\"").await, [1]);
        assert_eq!(numbers(&c, "OR").await, [1], "a word, not an operator");
        assert_eq!(numbers(&c, "title:field").await, [2]);
        assert_eq!(numbers(&c, "NEAR").await, [2]);
        assert!(numbers(&c, "").await.is_empty());
    }

    /// Both indexes follow a changed title and a deleted row.
    #[tokio::test]
    async fn the_indexes_follow_changes_and_deletes() {
        let (_d, c) = cache_with("search-follow", vec![titled(1, "flaky login", "", 10)]).await;
        assert_eq!(numbers(&c, "flaky").await, [1]);
        assert_eq!(numbers(&c, "laky").await, [1], "trigram");
        c.record_section_fetch(fetch("s", 200, true, vec![titled(1, "login race", "", 20)]))
            .await
            .unwrap();
        assert!(numbers(&c, "flaky").await.is_empty());
        assert!(numbers(&c, "laky").await.is_empty());
        assert_eq!(numbers(&c, "race").await, [1]);
        c.call(|conn: &mut Connection| {
            conn.execute("DELETE FROM section_members", [])
                .and_then(|_| conn.execute("DELETE FROM pull_requests", []))
                .and_then(|_| {
                    conn.execute(
                        "INSERT INTO pr_trigram (pr_trigram) VALUES ('integrity-check')",
                        [],
                    )
                })
                .and_then(|_| {
                    conn.execute("INSERT INTO pr_fts (pr_fts) VALUES ('integrity-check')", [])
                })
                .map_err(|e| crate::Error::cache("delete", e))
        })
        .await
        .unwrap();
        assert!(numbers(&c, "race").await.is_empty());
        assert!(numbers(&c, "gin").await.is_empty());
    }
}

/// NEX-32: the search indexes' tables never carry planner statistics.
/// Taken while an index is nearly empty, they made writes 5 times slower
/// for the rest of the session.
#[tokio::test]
async fn the_search_indexes_have_no_planner_statistics() {
    let dir = Dir::new("fts-stats");
    let stats = |cache: Cache| async move {
        cache
            .call(|conn: &mut Connection| {
                // Every FTS5 shadow table, whatever index it belongs to.
                conn.query_row(
                    "SELECT count(*) FROM sqlite_stat1
                     WHERE tbl GLOB '*_data' OR tbl GLOB '*_idx'
                        OR tbl GLOB '*_config' OR tbl GLOB '*_docsize'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(|e| crate::Error::cache("stats", e))
            })
            .await
            .unwrap()
    };
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    assert_eq!(stats(cache.clone()).await, 0, "a new cache");
    let prs: Vec<PrRecord> = (1..=50).map(|n| pr(1, n, "some title", n as i64)).collect();
    cache
        .record_section_fetch(fetch("s", 100, true, prs))
        .await
        .unwrap();
    let path = cache.path().to_owned();
    drop(cache);
    wait_until_closed(&path);
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    assert_eq!(stats(cache).await, 0, "an opened cache with rows");
}

/// NEX-32 part 3: review comments and landed headlines are searched too.
mod search_more {
    use super::*;
    use crate::events::{EventRecord, RepoEvents};
    use crate::landed::{EventState, LandedCommit, PrLink, RepoLanded};
    use crate::search::Field;

    pub(super) fn ev(id: u64, at: i64) -> EventRecord {
        EventRecord {
            key: format!("activity:{id}"),
            repo_db_id: 1,
            kind: "push".into(),
            git_ref: "refs/heads/main".into(),
            before_oid: Some("a".repeat(40)),
            after_oid: Some(format!("{id:040}")),
            actor_login: Some("lena".into()),
            actor_db_id: Some(7),
            actor_kind: ngt_proto::AuthorKind::Unknown,
            occurred_at: "2026-09-26T10:00:00Z".into(),
            occurred_at_ms: at,
        }
    }

    /// Landed commits in repo 1 (`org/repo1`): (event id, time, headline, PR).
    pub(super) async fn landed(cache: &Cache, commits: &[(u64, i64, &str, PrLink)], now: i64) {
        cache
            .record_repo(
                RepoRecord {
                    db_id: 1,
                    node_id: "R_1".into(),
                    full_name: "org/repo1".into(),
                    is_private: false,
                },
                now,
            )
            .await
            .unwrap();
        cache
            .record_repo_events(
                RepoEvents {
                    repo_db_id: 1,
                    events: commits.iter().map(|(id, at, _, _)| ev(*id, *at)).collect(),
                    etag: None,
                    complete_since_ms: None,
                    not_modified: false,
                    older_cursor: None,
                },
                now,
                now,
            )
            .await
            .unwrap();
        let landed = RepoLanded {
            repo_db_id: 1,
            branch: None,
            commits: commits
                .iter()
                .map(|(id, _, headline, pr)| LandedCommit {
                    oid: format!("{id:040}"),
                    event_key: format!("activity:{id}"),
                    position: 0,
                    headline: (*headline).into(),
                    author_login: Some("lena".into()),
                    pr: *pr,
                    pr_facts: None,
                    reverts: None,
                })
                .collect(),
            events: commits
                .iter()
                .map(|(id, ..)| (format!("activity:{id}"), EventState::Done))
                .collect(),
            runs: vec![],
            push: None,
            queue: None,
            runs_full: false,
            chain: None,
            releases: None,
            frontier: crate::landed::Frontier::Keep,
            chain_below: None,
            sizes: Vec::new(),
            closes: Default::default(),
            run_facts: Default::default(),
            rollups: Default::default(),
        };
        cache.record_landed(landed, now, now).await.unwrap();
    }

    #[tokio::test]
    async fn search_keeps_unknown_and_absent_pr_links_apart() {
        let dir = Dir::new("search-pr-link-states");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        landed(
            &cache,
            &[
                (1, 100, "Audit unknown link", PrLink::Unknown),
                (2, 101, "Audit no link", PrLink::None),
                (3, 102, "Audit linked PR", PrLink::Pr(12)),
            ],
            200,
        )
        .await;
        let found = cache.search("Audit".into(), 10).await.unwrap();
        assert_eq!(found.commits.len(), 3);
        let vis = crate::records::Visibility::default();
        for (id, known, number) in [(1, false, None), (2, true, None), (3, true, Some(12))] {
            let hit = found
                .commits
                .iter()
                .find(|c| c.oid == format!("{id:040}"))
                .unwrap();
            let record = crate::agent::search_commit(hit, &vis);
            assert_eq!(record["pr_known"], serde_json::json!(known));
            assert_eq!(record["pr"], serde_json::json!(number));
        }
    }

    /// A PR holds every term across its title, body and comments; the
    /// snippet comes from the comment when the PR's own text shows none.
    #[tokio::test]
    async fn comments_count_for_their_pr() {
        let dir = Dir::new("search-comments");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch(
                "s",
                100,
                true,
                vec![pr(1, 1, "a", 10), pr(1, 2, "Session cleanup", 20)],
            ))
            .await
            .unwrap();
        let mut d = detail(vec![], vec![thread("T_1", false, &[5])]);
        d.threads[0].comments[0].body = "The mutex is held across the await".into();
        cache.record_pr_detail(200, d).await.unwrap();
        let found = cache.search("mutex".into(), 10).await.unwrap();
        assert_eq!(found.total, 1);
        let hit = &found.hits[0];
        assert_eq!(hit.pr.id.number, 1);
        assert_eq!(hit.field, Some(Field::Comment));
        assert_eq!(hit.by.as_deref(), Some("reviewer"));
        assert!(!hit.words, "a comment hit ranks after the PR's own words");
        // One term in the title of PR 2, one in PR 1's comment: neither PR
        // holds both.
        assert_eq!(
            cache
                .search("session mutex".into(), 10)
                .await
                .unwrap()
                .total,
            0
        );
        // Both in PR 1: its title "a" is too short, so use its body.
        assert_eq!(
            cache.search("body mutex".into(), 10).await.unwrap().total,
            1
        );
        // A new detail replaces the comments: the old text is not found.
        cache
            .record_pr_detail(300, detail(vec![], vec![thread("T_1", false, &[6])]))
            .await
            .unwrap();
        assert_eq!(cache.search("mutex".into(), 10).await.unwrap().total, 0);
        assert_eq!(cache.search("comment 6".into(), 10).await.unwrap().total, 1);
    }

    /// #693: a hit says how old the text is that matched. A comment or a
    /// commit message is as old as the last detail read: a list sync after
    /// it moves the row's time and reads no comment.
    #[tokio::test]
    async fn a_comment_or_commit_hit_is_as_old_as_its_detail_read() {
        use crate::cache::{CommitMessage, PrCommits};
        let dir = Dir::new("search-read-time");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let list = |at| {
            fetch(
                "s",
                at,
                true,
                vec![pr(1, 1, "a", 10), pr(1, 2, "Session cleanup", 20)],
            )
        };
        cache.record_section_fetch(list(100)).await.unwrap();
        let mut d = detail(vec![], vec![thread("T_1", false, &[5])]);
        d.threads[0].comments[0].body = "The mutex is held across the await".into();
        d.commits = Some(PrCommits {
            messages: vec![CommitMessage {
                oid: "b".repeat(40),
                message: "Fix flaky zqxwidget".into(),
            }],
            total: 1,
        });
        cache.record_pr_detail(200, d).await.unwrap();
        // The list sync reads the rows again, and no comment or commit.
        cache.record_section_fetch(list(300)).await.unwrap();
        for (query, field) in [("mutex", Field::Comment), ("zqxwidget", Field::Commit)] {
            let found = cache.search(query.into(), 10).await.unwrap();
            let hit = &found.hits[0];
            assert_eq!((hit.pr.id.number, hit.field), (1, Some(field)));
            assert_eq!(hit.pr.fetched_at_ms, 300, "{query}: the row");
            assert_eq!(hit.read_at_ms, 200, "{query}: the text that matched");
            let record = crate::agent::search_hit(hit, &crate::records::Visibility::default());
            assert_eq!(record["read_at_ms"], 300, "{query}");
            assert_eq!(record["matched_read_at_ms"], 200, "{query}");
        }
        // A term in the body and a term in the comment: the snippet is
        // from the body, and the hit is still as old as the comment.
        let found = cache.search("body mutex".into(), 10).await.unwrap();
        let hit = &found.hits[0];
        assert_eq!((hit.field, hit.read_at_ms), (Some(Field::Body), 200));
        // Every term in the body: as old as the row, also with a detail.
        let found = cache.search("body of".into(), 10).await.unwrap();
        let hit = found.hits.iter().find(|h| h.pr.id.number == 1).unwrap();
        assert_eq!((hit.field, hit.read_at_ms), (Some(Field::Body), 300));
        // A PR with no detail: as old as its row.
        let found = cache.search("cleanup".into(), 10).await.unwrap();
        let hit = &found.hits[0];
        assert_eq!((hit.pr.id.number, hit.field), (2, Some(Field::Title)));
        assert_eq!(hit.read_at_ms, 300);
        // With no term, no text matched: the row's time stands.
        let found = cache.search("is:open".into(), 10).await.unwrap();
        assert!(found.hits.iter().all(|h| h.read_at_ms == 300), "{found:?}");
    }

    /// A PR's own commit messages find it (NEX-32 part 4). A commit keeps
    /// its row while it stays in the PR; a force push drops the gone ones;
    /// an answer that did not ask keeps what is stored.
    #[tokio::test]
    async fn commit_messages_count_for_their_pr() {
        use crate::cache::{CommitMessage, PrCommits};
        let dir = Dir::new("search-pr-commits");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch(
                "s",
                100,
                true,
                vec![pr(1, 1, "a", 10), pr(1, 2, "b", 20)],
            ))
            .await
            .unwrap();
        let commits = |oids: &[(char, &str)]| {
            let mut d = detail(vec![], vec![]);
            d.commits = Some(PrCommits {
                messages: oids
                    .iter()
                    .map(|(c, m)| CommitMessage {
                        oid: c.to_string().repeat(40),
                        message: (*m).into(),
                    })
                    .collect(),
                total: oids.len() as u64,
            });
            d
        };
        let keys = |cache: Cache| async move {
            cache
                .call(|conn: &mut Connection| {
                    let mut stmt = conn
                        .prepare("SELECT commit_pk, oid FROM pr_commits ORDER BY commit_pk")
                        .unwrap();
                    Ok(stmt
                        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
                        .unwrap()
                        .map(Result::unwrap)
                        .collect::<Vec<_>>())
                })
                .await
                .unwrap()
        };
        cache
            .record_pr_detail(
                200,
                commits(&[('a', "Add retries"), ('b', "Fix flaky zqxwidget")]),
            )
            .await
            .unwrap();
        let found = cache.search("zqxwidget".into(), 10).await.unwrap();
        assert_eq!(found.total, 1);
        let hit = &found.hits[0];
        assert_eq!(hit.field, Some(Field::Commit));
        assert_eq!(hit.oid.as_deref(), Some("b".repeat(40).as_str()));
        // Another PR's commit takes the next key: a row stored again would
        // get a new key, not its old one.
        let mut other = commits(&[('e', "Other")]);
        other.pr = pr(1, 2, "b", 20);
        cache.record_pr_detail(250, other).await.unwrap();
        let before = keys(cache.clone()).await;
        // A partial page cannot say which stored commits are gone.
        let mut partial = commits(&[('a', "Add retries")]);
        partial.commits.as_mut().unwrap().total = 101;
        cache.record_pr_detail(260, partial).await.unwrap();
        assert_eq!(cache.search("zqxwidget".into(), 10).await.unwrap().total, 1);
        // A force push: `b` is gone, `c` is new; `a` keeps its row.
        cache
            .record_pr_detail(300, commits(&[('a', "Add retries"), ('c', "Tidy")]))
            .await
            .unwrap();
        let after = keys(cache.clone()).await;
        assert_eq!(after[0], before[0], "an unchanged commit keeps its row");
        assert_eq!(after.len(), 3);
        assert_eq!(cache.search("zqxwidget".into(), 10).await.unwrap().total, 0);
        assert_eq!(cache.search("tidy".into(), 10).await.unwrap().total, 1);
        // An answer that did not ask for commits keeps them.
        cache
            .record_pr_detail(400, detail(vec![], vec![]))
            .await
            .unwrap();
        assert_eq!(cache.search("tidy".into(), 10).await.unwrap().total, 1);
    }

    /// Landed headlines: words first by rank, then text inside words,
    /// newest first; each hit knows its repo, PR and landing time.
    #[tokio::test]
    async fn landed_headlines_are_commit_hits() {
        let dir = Dir::new("search-landed");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let now = 10 * 24 * 3_600_000;
        landed(
            &cache,
            &[
                (
                    1,
                    now - 3_000,
                    "Refresh the token once (#12)",
                    PrLink::Pr(12),
                ),
                (2, now - 2_000, "Rename accessToken", PrLink::None),
                (3, now - 1_000, "Unrelated change", PrLink::None),
            ],
            now,
        )
        .await;
        let found = cache.search("token".into(), 10).await.unwrap();
        assert_eq!((found.total, found.commits_total), (0, 2));
        let c: Vec<_> = found
            .commits
            .iter()
            .map(|c| (c.oid.clone(), c.words))
            .collect();
        assert_eq!(
            c,
            [(format!("{:040}", 1), true), (format!("{:040}", 2), false)]
        );
        let first = &found.commits[0];
        assert_eq!(first.repo, "org/repo1");
        assert_eq!(first.pr, PrLink::Pr(12));
        assert_eq!(first.landed_at_ms, now - 3_000);
        assert_eq!(first.author.as_deref(), Some("lena"));
        assert!(
            first
                .snippet
                .parts
                .iter()
                .any(|p| p.hit && p.text == "token")
        );
    }

    /// NEX-376: a commit hit carries its PR's author and that account's
    /// kind as the landed sync read them: a bot, a person; without PR
    /// facts, not read (never a person).
    #[tokio::test]
    async fn a_commit_hit_knows_its_prs_author_kind() {
        use ngt_proto::AuthorKind::{Bot, User};
        let dir = Dir::new("search-landed-kind");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let now = 10 * 24 * 3_600_000;
        landed(
            &cache,
            &[
                (1, now - 3_000, "Bump the token crate (#12)", PrLink::Pr(12)),
                (2, now - 2_000, "Fix the token cache (#13)", PrLink::Pr(13)),
                (3, now - 1_000, "Token docs", PrLink::None),
            ],
            now,
        )
        .await;
        let conn = Connection::open(cache.path()).unwrap();
        conn.execute_batch(&format!(
            "UPDATE landed_commits SET pr_title = 'Bump', pr_author = 'renovate',
               pr_author_kind = 'bot' WHERE oid = '{:040}';
             UPDATE landed_commits SET pr_title = 'Fix', pr_author = 'lena-s',
               pr_author_kind = 'user' WHERE oid = '{:040}';",
            1, 2
        ))
        .unwrap();
        drop(conn);
        let found = cache.search("token".into(), 10).await.unwrap();
        let mut got: Vec<_> = found
            .commits
            .iter()
            .map(|c| (c.oid.clone(), c.author.clone(), c.pr_author.clone()))
            .collect();
        got.sort_by(|a, b| a.0.cmp(&b.0));
        let lena = Some("lena".to_owned());
        assert_eq!(
            got,
            [
                (
                    format!("{:040}", 1),
                    lena.clone(),
                    Some((Some("renovate".into()), Bot))
                ),
                (
                    format!("{:040}", 2),
                    lena.clone(),
                    Some((Some("lena-s".into()), User))
                ),
                (format!("{:040}", 3), lena, None),
            ]
        );
    }

    /// NEX-340: an empty landed window says when the newest stored
    /// landing of its repos was; a window with landings, or a repo with
    /// none stored, says nothing.
    #[tokio::test]
    async fn an_empty_landed_window_knows_the_last_landing() {
        let dir = Dir::new("landed-last");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let day = 24 * 3_600_000;
        let now = 40 * day;
        landed(
            &cache,
            &[
                (1, now - 9 * day, "Older", PrLink::None),
                (2, now - 5 * day, "Newest", PrLink::None),
            ],
            now,
        )
        .await;
        let feed = |since: i64, repo: Option<&str>| {
            let filter = crate::landed::Filter {
                repo: repo.map(str::to_owned),
                ..Default::default()
            };
            cache.landed_feed(filter, since, now, vec![1], false)
        };
        let empty = feed(now - day, None).await.unwrap();
        assert!(empty.rows.is_empty());
        assert_eq!(empty.last_landed_ms, Some(now - 5 * day));
        let some = feed(now - 7 * day, None).await.unwrap();
        assert_eq!((some.total, some.last_landed_ms), (1, None));
        let other = feed(now - day, Some("org/other")).await.unwrap();
        assert_eq!(other.last_landed_ms, None, "no landing of that repo");
    }

    /// NEX-159: qualifiers test stored columns, alone or with terms. A
    /// landed commit has no PR state, so `is:open` and `-is:open` both
    /// leave it out; a commit with no PR is known not to be `#1`.
    #[tokio::test]
    async fn qualifiers_choose_by_stored_columns() {
        let day = 24 * 3_600_000;
        let now = 100 * day;
        let make = |repo, n, title: &str, author: Option<&str>, state, draft, ago: i64| {
            let mut p = pr(repo, n, title, now - ago * day);
            p.author_login = author.map(str::to_owned);
            p.state = state;
            p.is_draft = draft;
            p
        };
        let _d = Dir::new("search-qualifiers");
        let c = Cache::open(&_d.0, &owner(1, "repo")).unwrap();
        c.record_section_fetch(fetch(
            "s",
            now,
            true,
            vec![
                make(
                    1,
                    1,
                    "Fix token race",
                    Some("lena"),
                    PrState::Open,
                    false,
                    1,
                ),
                make(
                    1,
                    2,
                    "Token docs",
                    Some("mkoenig"),
                    PrState::Merged,
                    false,
                    10,
                ),
                make(2, 3, "Token cache", Some("Lena"), PrState::Open, true, 2),
                make(2, 4, "Other", None, PrState::Closed, false, 3),
            ],
        ))
        .await
        .unwrap();
        landed(
            &c,
            &[
                (5, now - day, "token headline", PrLink::Pr(1)),
                (6, now - 20 * day, "token old", PrLink::None),
                // NEX-181: GitHub did not say which PR, if any.
                (7, now - 30 * day, "token unknown", PrLink::Unknown),
            ],
            now,
        )
        .await;
        let found = |q: &str| {
            let c = &c;
            let q = q.to_owned();
            async move {
                let f = c.search_at(q, 50, now, None).await.unwrap();
                let mut prs: Vec<u64> = f.hits.iter().map(|h| h.pr.id.number).collect();
                prs.sort_unstable();
                let mut commits: Vec<u64> = f
                    .commits
                    .iter()
                    .map(|c| c.oid.trim_start_matches('0').parse().unwrap())
                    .collect();
                commits.sort_unstable();
                assert_eq!((f.total, f.commits_total), (prs.len(), commits.len()));
                (prs, commits)
            }
        };
        let none: Vec<u64> = Vec::new();
        assert_eq!(found("author:lena").await, (vec![1, 3], vec![5, 6, 7]));
        assert_eq!(
            found("author:Lena").await,
            (vec![3], none.clone()),
            "smart case"
        );
        // A deleted author is known not to be lena, as in `/`.
        assert_eq!(found("-author:lena").await, (vec![2, 4], none.clone()));
        assert_eq!(
            found("token author:lena").await,
            (vec![1, 3], vec![5, 6, 7])
        );
        assert_eq!(found("repo:repo2").await, (vec![3, 4], none.clone()));
        assert_eq!(found("org:org").await, (vec![1, 2, 3, 4], vec![5, 6, 7]));
        assert_eq!(found("org:repo").await, (none.clone(), none.clone()));
        // A name with a `/` and `org:` take the whole name (NEX-269).
        assert_eq!(found("repo:org/repo").await, (none.clone(), none.clone()));
        assert_eq!(found("repo:org/").await, (vec![1, 2, 3, 4], vec![5, 6, 7]));
        assert_eq!(found("repo:org/repo1").await, (vec![1, 2], vec![5, 6, 7]));
        assert_eq!(found("-repo:org/repo1").await, (vec![3, 4], none.clone()));
        assert_eq!(found("repo:Org/repo1").await, (none.clone(), none.clone()));
        assert_eq!(found("org:or").await, (none.clone(), none.clone()));
        assert_eq!(found("is:merged|closed").await, (vec![2, 4], none.clone()));
        assert_eq!(found("-is:open").await, (vec![2, 4], none.clone()));
        assert_eq!(found("is:draft token").await, (vec![3], none.clone()));
        assert_eq!(
            found("is:commit token").await,
            (none.clone(), vec![5, 6, 7])
        );
        assert_eq!(found("is:pr token").await, (vec![1, 2, 3], none.clone()));
        // A commit whose PR is not known is in neither (7).
        assert_eq!(found("#1").await, (vec![1], vec![5]));
        assert_eq!(found("-#1 token").await, (vec![2, 3], vec![6]));
        assert_eq!(found("since:5d").await, (vec![1, 3, 4], vec![5]));
        assert_eq!(found("-since:5d").await, (vec![2], vec![6, 7]));
        // A commit is not known to be a draft or not: `-is:draft` too
        // leaves it out.
        assert_eq!(
            found("since:1w token -is:draft").await,
            (vec![1], none.clone())
        );
        assert_eq!(found("since:1w token").await, (vec![1, 3], vec![5]));
        // Any other `name:` is text, as before.
        assert_eq!(found("title:x").await, (none.clone(), none.clone()));
        for (q, says) in [("is:foo", "is:pr|commit"), ("since:5x", "since:30m")] {
            let err = c.search_at(q.into(), 50, now, None).await.unwrap_err();
            assert_eq!(err.code(), crate::error::ErrorCode::Usage, "{q}");
            assert!(err.to_string().contains(says), "{q}: {err}");
        }
        // Qualifiers alone rank by the newest update.
        let f = c.search_at("org:org".into(), 50, now, None).await.unwrap();
        let order: Vec<u64> = f.hits.iter().map(|h| h.pr.id.number).collect();
        assert_eq!(order, [1, 3, 4, 2]);
        assert!(f.hits.iter().all(|h| h.words));
    }

    /// Old events leave with their landed commits, and their headlines
    /// leave the search too.
    #[tokio::test]
    async fn pruned_headlines_are_not_found() {
        let dir = Dir::new("search-landed-prune");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let day = 24 * 3_600_000;
        let now = 100 * day;
        landed(
            &cache,
            &[(1, now - day, "zqxheadlineword", PrLink::None)],
            now,
        )
        .await;
        assert_eq!(
            cache
                .search("zqxheadlineword".into(), 10)
                .await
                .unwrap()
                .commits_total,
            1
        );
        // A later sync, past the events' retention.
        let later = now + crate::events::RETENTION.as_millis() as i64 + day;
        cache
            .record_repo_events(
                RepoEvents {
                    repo_db_id: 1,
                    events: vec![],
                    etag: None,
                    complete_since_ms: None,
                    not_modified: false,
                    older_cursor: None,
                },
                later,
                later,
            )
            .await
            .unwrap();
        assert_eq!(
            cache
                .search("zqxheadlineword".into(), 10)
                .await
                .unwrap()
                .commits_total,
            0
        );
        let bytes = file_bytes(&cache);
        assert!(
            !holds(&bytes, "zqxheadlineword"),
            "the headline left the file"
        );
    }

    /// NEX-325: search follows the scope. The scope's repos give the
    /// rows; matches outside it are counted, never silent. A search that
    /// names a full repo outside the scope is an explicit ask and reads
    /// it; a hidden repo (`-repo:`) is no ask.
    #[tokio::test]
    async fn search_follows_the_scope() {
        let dir = Dir::new("search-scope");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let now = 10 * 24 * 3_600_000;
        cache
            .record_section_fetch(fetch(
                "s",
                100,
                true,
                vec![
                    pr(1, 1, "Token refresh", 10),
                    pr(1, 2, "Token parser", 20),
                    pr(2, 3, "Token cache", 30),
                ],
            ))
            .await
            .unwrap();
        landed(
            &cache,
            &[(1, now - 1_000, "Refresh the token", PrLink::None)],
            now,
        )
        .await;
        let scope = |f: &str| {
            Some(std::sync::Arc::new(
                crate::scope::Scope::parse(None, f).unwrap(),
            ))
        };
        let found = |q: &str, s| {
            let cache = cache.clone();
            let q = q.to_owned();
            async move { cache.search_at(q, 50, now, s).await.unwrap() }
        };
        let all = found("token", None).await;
        assert_eq!((all.total, all.commits_total), (3, 1));
        assert_eq!((all.outside, all.commits_outside), (0, 0));
        let held = found("token", scope("org/repo2")).await;
        let numbers: Vec<_> = held.hits.iter().map(|h| h.pr.id.number).collect();
        assert_eq!(numbers, [3]);
        assert!(held.commits.is_empty());
        assert_eq!((held.total, held.commits_total), (1, 0));
        assert_eq!((held.outside, held.commits_outside), (2, 1));
        // An org hidden: the same.
        let hid = found("token", scope("-org/repo1")).await;
        assert_eq!((hid.total, hid.outside, hid.commits_outside), (1, 2, 1));
        // An explicit ask outside the scope reads that repo.
        let asked = found("token repo:org/repo1", scope("org/repo2")).await;
        assert_eq!((asked.total, asked.commits_total), (2, 1));
        assert_eq!((asked.outside, asked.commits_outside), (0, 0));
        // A hidden repo is no ask: the scope applies.
        let not = found("token -repo:org/repo2", scope("org/repo2")).await;
        assert_eq!((not.total, not.outside, not.commits_outside), (0, 2, 1));
        // The limit cuts the rows, never the counts.
        let one = cache
            .search_at("token".into(), 1, now, scope("org/repo1"))
            .await
            .unwrap();
        assert_eq!((one.hits.len(), one.total, one.outside), (1, 2, 1));
    }
}

/// NEX-64: `:next` from what the three built-in searches and my PRs'
/// details stored.
mod next {
    use super::*;
    use crate::merge::{MergeFacts, QueueEntry};
    use crate::next::{Reason, Source, derive};

    const NOW: i64 = 1_000_000;

    fn row(
        number: u64,
        updated: i64,
        ci: Option<CiState>,
        review: Option<ReviewDecision>,
    ) -> PrRecord {
        with_ci(pr(1, number, &format!("PR {number}"), updated), ci, review)
    }

    fn reviewed_row(number: u64, updated: i64, my_review_on: Option<&str>) -> PrRecord {
        let mut p = row(number, updated, Some(CiState::Success), None);
        let d = p.details.as_mut().unwrap();
        d.my_review = my_review_on.map(|oid| {
            Some(crate::review::ReviewedAt {
                commit_oid: oid.into(),
                submitted_at_ms: 1,
            })
        });
        p
    }

    fn facts(state: &str, queue: Option<u32>) -> MergeFacts {
        MergeFacts {
            below: None,
            state: Some(state.into()),
            mergeable: Some("MERGEABLE".into()),
            queue: queue.map(|position| QueueEntry {
                position,
                state: "QUEUED".into(),
                eta_secs: None,
            }),
            rules: None,
        }
    }

    async fn store(cache: &Cache, source: Source, prs: Vec<PrRecord>) {
        cache
            .record_section_fetch(fetch(&source.section().key, 100, true, prs))
            .await
            .unwrap();
    }

    async fn stored_detail(cache: &Cache, p: PrRecord, merge: MergeFacts) {
        let mut d = detail(vec![], vec![]);
        d.pr = p;
        d.merge = Some(merge);
        cache.record_pr_detail(200, d).await.unwrap();
    }

    /// NEX-343: the queue reads the stored threads of others' PRs I
    /// reviewed, as the cache's login: a reply after mine waits on me. A
    /// PR with no stored detail is "threads not read"; the next sync reads
    /// it, and the one that waits again (a resolve may not move its update),
    /// but not a PR read since its last update with nothing that waits.
    #[tokio::test]
    async fn a_reply_on_my_thread_in_a_reviewed_pr_returns_it() {
        let dir = Dir::new("next-replies");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let waits = reviewed_row(21, 10, Some(&"a".repeat(40)));
        let quiet = reviewed_row(22, 10, Some(&"a".repeat(40)));
        let never = reviewed_row(23, 10, Some(&"a".repeat(40)));
        let reviewed = vec![waits.clone(), quiet.clone(), never];
        store(&cache, Source::Reviewed, reviewed).await;
        let mut th = thread("T_21", false, &[5, 6]);
        th.comments[0].author_login = Some("user1".into());
        for (p, th) in [(waits, th), (quiet, thread("T_22", false, &[7]))] {
            let mut d = detail(vec![], vec![th]);
            d.pr = p;
            // Read with the words (NEX-372): no word asks me.
            d.conversation = Some(said(vec![], vec![]));
            cache.record_pr_detail(200, d).await.unwrap();
        }
        let inputs = cache.next_inputs(100).await.unwrap();
        assert_eq!(inputs.me.as_deref(), Some("user1"));
        let mut reads: Vec<u64> = crate::next::replies_to_read(&inputs, "user1")
            .iter()
            .map(|p| p.id.number)
            .collect();
        reads.sort_unstable();
        assert_eq!(reads, [21, 23]);
        let q = derive(inputs, NOW);
        assert_eq!(codes(&q), [(21, vec!["threads_wait_on_me"])]);
        assert_eq!(q.rows[0].facts_at_ms, Some(200));
        assert_eq!(q.unknown.threads_not_read, 1, "#23");
    }

    /// A conversation read whole, with its reviews' text (NEX-372).
    fn said(comments: Vec<ConversationComment>, reviews: Vec<ReviewWord>) -> Conversation {
        Conversation {
            total: comments.len() as u64,
            comments,
            reviews: Some(ReviewWords {
                total: reviews.len() as u64,
                reviews,
            }),
        }
    }

    fn comment(id: u64, who: &str, at: i64, body: &str) -> ConversationComment {
        ConversationComment {
            db_id: id,
            author_login: Some(who.into()),
            author_kind: ngt_proto::AuthorKind::User,
            body: body.into(),
            created_at_ms: at,
            minimized: false,
            minimized_reason: None,
        }
    }

    fn review(who: &str, kind: ngt_proto::AuthorKind, at: i64, body: &str) -> ReviewWord {
        ReviewWord {
            author_login: Some(who.into()),
            author_kind: kind,
            state: "COMMENTED".into(),
            body: body.into(),
            submitted_at_ms: at,
            minimized: false,
        }
    }

    /// NEX-372: a comment or a review's text that names me after my last
    /// word on the PR puts it in RETURNED TO YOU, stored and read back as
    /// the queue reads it: on a PR I only commented on (no review of mine
    /// is a known fact), with a bot's review, and on my own PR. My later
    /// review (a reply in a thread too), a hidden word and a mention in
    /// code ask nothing. Words read before the PR's last update, or a read
    /// with no reviews' text, are not known; the next sync reads them.
    #[tokio::test]
    async fn a_word_that_asks_me_returns_the_pr() {
        use ngt_proto::AuthorKind::{Bot, User};
        let dir = Dir::new("next-asked");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let commented = |n: u64, updated: i64| {
            let mut p = reviewed_row(n, updated, None);
            // The search said: no review of mine.
            p.details.as_mut().unwrap().my_review = Some(None);
            p
        };
        let mine_asked = row(41, 10, Some(CiState::Failure), None);
        let words = [
            // A person asks me after my comment.
            (
                commented(31, 10),
                said(
                    vec![
                        comment(1, "user1", 5, "I think so."),
                        comment(2, "lena", 7, "@user1 can you look?"),
                    ],
                    vec![],
                ),
            ),
            // A bot's review asks me after my comment.
            (
                commented(32, 10),
                said(
                    vec![comment(3, "user1", 5, "Done.")],
                    vec![review("copilot", Bot, 8, "@USER1 please check")],
                ),
            ),
            // My later reply in a thread answers it.
            (
                commented(33, 10),
                said(
                    vec![comment(4, "lena", 5, "@user1 ping")],
                    vec![review("user1", User, 6, "")],
                ),
            ),
            // Hidden, and in code: no ask.
            (
                commented(34, 10),
                said(
                    vec![
                        ConversationComment {
                            minimized: true,
                            minimized_reason: Some("OFF_TOPIC".into()),
                            ..comment(5, "spam", 5, "@user1 buy")
                        },
                        comment(6, "lena", 6, "run `ngt @user1`"),
                    ],
                    vec![],
                ),
            ),
            // Read before the PR's last update.
            (
                commented(35, 5),
                said(vec![comment(7, "lena", 4, "@user1 hi")], vec![]),
            ),
            // Read before NEX-372: no reviews' text.
            (
                commented(36, 10),
                Conversation {
                    reviews: None,
                    ..said(vec![comment(8, "lena", 4, "@user1 hi")], vec![])
                },
            ),
            (
                mine_asked.clone(),
                said(vec![comment(9, "max", 3, "@user1 why red?")], vec![]),
            ),
            // GitHub cut the comments, and none held is mine: a sync
            // cannot tell more (review of #619).
            (
                commented(37, 10),
                Conversation {
                    total: 60,
                    ..said(vec![comment(10, "lena", 9, "thanks")], vec![])
                },
            ),
        ];
        for (p, c) in words {
            let mut d = detail(vec![], vec![]);
            d.pr = p;
            d.conversation = Some(c);
            cache.record_pr_detail(200, d).await.unwrap();
        }
        // The search ran after the reads: #35 changed since.
        let reviewed = vec![
            commented(31, 10),
            commented(32, 10),
            commented(33, 10),
            commented(34, 10),
            commented(35, 10),
            commented(36, 10),
            commented(37, 10),
        ];
        store(&cache, Source::Reviewed, reviewed).await;
        store(&cache, Source::Mine, vec![mine_asked]).await;
        let inputs = cache.next_inputs(100).await.unwrap();
        let mut reads: Vec<u64> = crate::next::replies_to_read(&inputs, "user1")
            .iter()
            .map(|p| p.id.number)
            .collect();
        reads.sort_unstable();
        // #31 and #32 ask me: read again each sync, so their facts stay
        // fresh and a hidden asking word is seen (review of #619). A cut
        // list (#37) is not read again: it stays cut.
        assert_eq!(reads, [31, 32, 35, 36]);
        let q = derive(inputs, NOW);
        let mut got = codes(&q);
        got.sort();
        assert_eq!(
            got,
            [
                (31, vec!["asked"]),
                (32, vec!["asked"]),
                (41, vec!["ci_failed_on_mine", "asked"]),
            ]
        );
        let row = |n: u64| q.rows.iter().find(|r| r.pr.id.number == n).unwrap();
        assert_eq!(row(31).lane(), crate::next::Lane::Returned);
        assert_eq!(row(41).lane(), crate::next::Lane::YourMove);
        let asked = row(31).asked().unwrap();
        assert_eq!(asked.by, [(Some("lena".to_owned()), User)]);
        assert_eq!((asked.first_ms, asked.newest_ms), (7, 7));
        assert_eq!(row(32).asked().unwrap().bots(), 1);
        assert_eq!(row(31).waits_since_ms(), Some(7));
        assert_eq!(row(31).facts_at_ms, Some(200));
        assert!(row(31).fingerprint().ends_with("|replies=0|asked=7"));
        assert_eq!(q.unknown.review_not_known, 0, "no review of mine is known");
        assert_eq!(q.unknown.asks_not_known, 3, "#35, #36 and #37");
        assert_eq!(q.unknown.asks_cut, 1, "#37: a sync does not help");
        // #41 is mine with no merge facts read: one PR, counted once.
        assert_eq!(q.unknown.prs, 4);
    }

    /// NEX-372: the digest of a PR's words is written with its detail,
    /// and the schema refuses one the code should never write: an
    /// `asked` with nobody who asked, a state it does not know, or no
    /// login it was read for.
    #[tokio::test]
    async fn the_words_digest_is_stored_and_the_schema_guards_it() {
        let dir = Dir::new("next-asks-digest");
        let path = {
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            let mut d = detail(vec![], vec![]);
            d.conversation = Some(said(
                vec![comment(1, "lena", 7, "@user1 can you look?")],
                vec![],
            ));
            cache.record_pr_detail(200, d).await.unwrap();
            cache.path().to_owned()
        };
        let conn = Connection::open(&path).unwrap();
        let stored: String = conn
            .query_row("SELECT asks_json FROM pr_detail_state", [], |r| r.get(0))
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&stored).unwrap();
        assert_eq!(
            (v["me"].as_str(), v["state"].as_str(), v["first"].as_i64()),
            (Some("user1"), Some("asked"), Some(7))
        );
        for bad in [
            r#"{"me":"user1","state":"asked","first":1,"newest":1,"by":[]}"#,
            r#"{"me":"user1","state":"asked"}"#,
            r#"{"me":"user1","state":"asked","first":2,"newest":1,"by":[{}]}"#,
            r#"{"me":"user1","state":"maybe"}"#,
            r#"{"state":"no"}"#,
            r#"{"me":"user1","state":"no","first":1,"newest":1,"by":[{}]}"#,
        ] {
            let refused = conn.execute("UPDATE pr_detail_state SET asks_json = ?1", [bad]);
            assert!(refused.is_err(), "{bad}");
        }
        for good in [
            r#"{"me":"user1","state":"no"}"#,
            r#"{"me":"user1","state":"cut"}"#,
        ] {
            conn.execute("UPDATE pr_detail_state SET asks_json = ?1", [good])
                .unwrap();
        }
    }

    /// NEX-372: the step upgrades a cache in place. A stored detail keeps
    /// its row with no digest of its words: `:next` says "not known",
    /// never "no", and the next sync reads the PR again.
    #[tokio::test]
    async fn the_asks_step_upgrades_in_place() {
        let dir = Dir::new("next-asks-upgrade");
        let path = {
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            let p = reviewed_row(51, 10, None);
            let mut d = detail(vec![], vec![]);
            d.pr = p.clone();
            d.conversation = Some(said(vec![comment(1, "lena", 7, "@user1 ?")], vec![]));
            cache.record_pr_detail(200, d).await.unwrap();
            store(&cache, Source::Reviewed, vec![p]).await;
            cache.path().to_owned()
        };
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(UNDO_83).unwrap();
        conn.execute_batch("PRAGMA user_version = 82;").unwrap();
        drop(conn);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let inputs = cache.next_inputs(100).await.unwrap();
        let reads: Vec<u64> = crate::next::replies_to_read(&inputs, "user1")
            .iter()
            .map(|p| p.id.number)
            .collect();
        assert_eq!(reads, [51]);
        let q = derive(inputs, NOW);
        assert!(codes(&q).is_empty(), "{:?}", codes(&q));
        assert_eq!(q.unknown.asks_not_known, 1);
        assert_eq!(q.unknown.asks_cut, 0, "a sync reads it");
    }

    /// NEX-372: a digest written for another login (the account was
    /// renamed) is not this login's: "not known", and read again.
    #[tokio::test]
    async fn a_renamed_account_reads_its_words_again() {
        let dir = Dir::new("next-asks-renamed");
        {
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            let p = reviewed_row(52, 10, None);
            let mut d = detail(vec![], vec![]);
            d.pr = p.clone();
            d.conversation = Some(said(vec![comment(1, "lena", 7, "@user1 ?")], vec![]));
            cache.record_pr_detail(200, d).await.unwrap();
            store(&cache, Source::Reviewed, vec![p]).await;
        }
        let renamed = Owner {
            login: "newname".into(),
            ..owner(1, "repo")
        };
        let cache = Cache::open(&dir.0, &renamed).unwrap();
        let inputs = cache.next_inputs(100).await.unwrap();
        assert_eq!(inputs.me.as_deref(), Some("newname"));
        let reads: Vec<u64> = crate::next::replies_to_read(&inputs, "newname")
            .iter()
            .map(|p| p.id.number)
            .collect();
        assert_eq!(reads, [52]);
        let q = derive(inputs, NOW);
        assert!(codes(&q).is_empty(), "{:?}", codes(&q));
        assert_eq!(q.unknown.asks_not_known, 1);
    }

    fn codes(q: &crate::next::NextQueue) -> Vec<(u64, Vec<&'static str>)> {
        q.rows
            .iter()
            .map(|r| (r.pr.id.number, r.reasons.iter().map(Reason::code).collect()))
            .collect()
    }

    /// NEX-126: a merge reason carries the read time of the stored detail
    /// it rests on. Older than `STALE_MS` (a refresh failed, or the PR is
    /// past the `DETAILS` cap), the row says its facts are old; a reason
    /// from the list query has no such time.
    #[tokio::test]
    async fn a_merge_reason_carries_the_age_of_its_facts() {
        let dir = Dir::new("next-facts-age");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let green = |n| {
            row(
                n,
                10,
                Some(CiState::Success),
                Some(ReviewDecision::Approved),
            )
        };
        let mut failing = row(
            3,
            10,
            Some(CiState::Failure),
            Some(ReviewDecision::Approved),
        );
        failing.details.as_mut().unwrap().head_sha = Some("c".repeat(40));
        store(&cache, Source::Mine, vec![green(1), green(2), failing]).await;
        // 1: ready, facts read long ago. 2: in the queue, read just now.
        stored_detail(&cache, green(1), facts("CLEAN", None)).await;
        let mut fresh = detail(vec![], vec![]);
        fresh.pr = green(2);
        fresh.merge = Some(facts("CLEAN", Some(1)));
        cache.record_pr_detail(NOW - 1_000, fresh).await.unwrap();
        let q = derive(cache.next_inputs(100).await.unwrap(), NOW);
        let at = |n: u64| q.rows.iter().find(|r| r.pr.id.number == n).unwrap();
        assert_eq!(at(1).facts_at_ms, Some(200));
        assert_eq!(at(1).old_facts(NOW), Some(200));
        assert_eq!(at(2).facts_at_ms, Some(NOW - 1_000));
        assert_eq!(at(2).old_facts(NOW), None, "fresh facts");
        assert_eq!(at(3).facts_at_ms, None, "CI comes from the list query");
        assert_eq!(q.old_facts(NOW), 1);
    }

    /// NEX-140: a row the last sync of its search did not see (it was
    /// incomplete, so it removed nothing) says so, with when a sync last
    /// saw it there: its reason may be gone. Each reason is judged by its
    /// own search.
    #[tokio::test]
    async fn a_row_the_last_sync_did_not_see_is_marked() {
        let dir = Dir::new("next-not-seen");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let asked = Source::ReviewRequested.section().key;
        let failing = |n| row(n, 10, Some(CiState::Failure), None);
        store(
            &cache,
            Source::ReviewRequested,
            vec![failing(1), failing(2)],
        )
        .await;
        store(&cache, Source::Mine, vec![failing(3)]).await;
        cache
            .record_section_fetch(fetch(&asked, 300, false, vec![failing(1)]))
            .await
            .unwrap();
        let q = derive(cache.next_inputs(100).await.unwrap(), NOW);
        let at = |n: u64| q.rows.iter().find(|r| r.pr.id.number == n).unwrap();
        assert_eq!(at(1).not_seen_since_ms, None);
        assert_eq!(at(2).not_seen_since_ms, Some(100));
        assert_eq!(at(3).not_seen_since_ms, None, "its own search saw it");
        assert_eq!(q.not_seen(), 1);
    }

    /// A host merge state alone does not meet the queue's requirement
    /// for known green CI and an approved review decision.
    #[tokio::test]
    async fn ready_requires_green_ci_and_an_approved_review() {
        let dir = Dir::new("next-ready-facts");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let states = [
            (Some(CiState::Success), Some(ReviewDecision::Approved)),
            (Some(CiState::Pending), Some(ReviewDecision::Approved)),
            (Some(CiState::Expected), Some(ReviewDecision::Approved)),
            (None, Some(ReviewDecision::Approved)),
            (Some(CiState::Success), Some(ReviewDecision::ReviewRequired)),
            (Some(CiState::Success), None),
        ];
        let mut prs: Vec<_> = states
            .iter()
            .enumerate()
            .map(|(i, (ci, review))| row(i as u64 + 1, 10, *ci, *review))
            .collect();
        let mut unknown_ci = prs[0].clone();
        unknown_ci.number = 7;
        unknown_ci.node_id = "PR_1_7".into();
        unknown_ci.details.as_mut().unwrap().ci_known = false;
        unknown_ci.details.as_mut().unwrap().ci_state = None;
        prs.push(unknown_ci);
        let mut unknown_review = prs[0].clone();
        unknown_review.number = 8;
        unknown_review.node_id = "PR_1_8".into();
        unknown_review.details.as_mut().unwrap().review_known = false;
        unknown_review.details.as_mut().unwrap().review_decision = None;
        prs.push(unknown_review);
        // NEX-168: no decision from GitHub, and nobody approved: known,
        // not ready. With what reviewers said not read: not known.
        prs[5].details.as_mut().unwrap().opinions = Some(Some(crate::review::Opinions {
            approved: 0,
            changes_requested: 0,
            bots: None,
        }));
        let mut no_decision = prs[5].clone();
        no_decision.number = 9;
        no_decision.node_id = "PR_1_9".into();
        no_decision.details.as_mut().unwrap().opinions = None;
        prs.push(no_decision);
        store(&cache, Source::Mine, prs.clone()).await;
        for p in prs {
            stored_detail(&cache, p, facts("CLEAN", None)).await;
        }
        let q = derive(cache.next_inputs(100).await.unwrap(), NOW);
        assert_eq!(codes(&q), [(1, vec!["ready_to_merge"])]);
        assert_eq!(q.unknown.state_not_known, 4);
    }

    /// Every reason from stored facts, others first, in lanes; with no
    /// ask time known, the oldest update first within a lane (NEX-341),
    /// failing before blocked in YOUR MOVE (NEX-355); what ngt cannot
    /// tell is counted, not shown.
    #[tokio::test]
    async fn the_queue_gives_a_reason_per_pr_in_the_founders_order() {
        let dir = Dir::new("next-queue");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let head = "a".repeat(40);
        let old = "b".repeat(40);
        store(
            &cache,
            Source::ReviewRequested,
            vec![
                row(1, 50, None, None),
                row(2, 40, None, None),
                reviewed_row(3, 30, Some(&old)),
            ],
        )
        .await;
        store(
            &cache,
            Source::Reviewed,
            vec![
                reviewed_row(3, 30, Some(&old)),  // asked again, and new commits
                reviewed_row(4, 20, Some(&old)),  // new commits
                reviewed_row(5, 10, Some(&head)), // nothing new: not in the queue
                reviewed_row(6, 5, None),         // my review not known
            ],
        )
        .await;
        let mine = vec![
            row(
                10,
                90,
                Some(CiState::Failure),
                Some(ReviewDecision::ChangesRequested),
            ),
            row(
                11,
                80,
                Some(CiState::Success),
                Some(ReviewDecision::Approved),
            ),
            row(
                12,
                70,
                Some(CiState::Success),
                Some(ReviewDecision::Approved),
            ),
            row(
                13,
                60,
                Some(CiState::Success),
                Some(ReviewDecision::Approved),
            ),
            row(
                14,
                55,
                Some(CiState::Pending),
                Some(ReviewDecision::ReviewRequired),
            ),
            // GitHub lets it merge (UNSTABLE: only checks that are not
            // required fail), but it is not green: not ready to merge.
            row(
                15,
                85,
                Some(CiState::Failure),
                Some(ReviewDecision::Approved),
            ),
            // Blocked only by reviews to come: it waits on others.
            row(
                16,
                45,
                Some(CiState::Success),
                Some(ReviewDecision::ReviewRequired),
            ),
        ];
        store(&cache, Source::Mine, mine.clone()).await;
        stored_detail(&cache, mine[0].clone(), facts("BLOCKED", None)).await;
        stored_detail(&cache, mine[1].clone(), facts("DIRTY", None)).await;
        stored_detail(&cache, mine[2].clone(), facts("CLEAN", None)).await;
        stored_detail(&cache, mine[3].clone(), facts("CLEAN", Some(2))).await;
        stored_detail(&cache, mine[5].clone(), facts("UNSTABLE", None)).await;
        stored_detail(&cache, mine[6].clone(), facts("BLOCKED", None)).await;
        // #14 has no stored detail: its merge state is not known.
        let q = derive(cache.next_inputs(100).await.unwrap(), NOW);
        assert_eq!(
            codes(&q),
            [
                (4, vec!["re_review"]),
                (3, vec!["review_requested", "re_review"]),
                (2, vec!["review_requested"]),
                (1, vec!["review_requested"]),
                // YOUR MOVE: failing first (NEX-355), then blocked.
                (15, vec!["ci_failed_on_mine"]),
                (10, vec!["changes_requested_on_mine", "ci_failed_on_mine"]),
                (11, vec!["blocked"]),
                (13, vec!["in_merge_queue"]),
                (12, vec!["ready_to_merge"]),
            ]
        );
        let blocked = q.rows.iter().find(|r| r.pr.id.number == 11).unwrap();
        let Reason::Blocked(b) = &blocked.reasons[0] else {
            unreachable!()
        };
        assert_eq!(
            b.iter().map(|b| b.code()).collect::<Vec<_>>(),
            ["conflicts"]
        );
        assert_eq!(q.unknown.review_not_known, 1);
        assert_eq!(q.unknown.merge_not_read, 1);
        assert!(q.sources.iter().all(|(_, s)| s.is_some()));
    }

    /// NEX-342: the read after my review stores it before the
    /// review-requested search syncs again. My review after the search
    /// last saw the PR answered that request: the PR leaves the queue at
    /// once. A later search that still returns it (asked again) brings
    /// it back.
    #[tokio::test]
    async fn my_newer_review_answers_the_review_request() {
        let dir = Dir::new("next-answered");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let asked = row(1, 50, Some(CiState::Success), None);
        store(&cache, Source::ReviewRequested, vec![asked.clone()]).await;
        let q = derive(cache.next_inputs(100).await.unwrap(), NOW);
        assert_eq!(codes(&q), [(1, vec!["review_requested"])]);
        // I approve at 150; the write reads the PR again at 200.
        let mut reviewed = asked;
        reviewed.updated_at_ms = 150;
        reviewed.details.as_mut().unwrap().my_review = Some(Some(crate::review::ReviewedAt {
            commit_oid: "a".repeat(40),
            submitted_at_ms: 150,
        }));
        stored_detail(&cache, reviewed.clone(), facts("CLEAN", None)).await;
        let q = derive(cache.next_inputs(100).await.unwrap(), NOW);
        assert_eq!(codes(&q), [], "my review answered the request");
        let key = Source::ReviewRequested.section().key;
        cache
            .record_section_fetch(fetch(&key, 300, true, vec![reviewed]))
            .await
            .unwrap();
        let q = derive(cache.next_inputs(100).await.unwrap(), NOW);
        assert_eq!(codes(&q), [(1, vec!["review_requested"])], "asked again");
    }

    /// The prune keeps the built-in searches' rows as it keeps the
    /// configured sections'.
    #[tokio::test]
    async fn the_prune_keeps_the_built_in_searches() {
        let dir = Dir::new("next-prune");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        store(&cache, Source::Reviewed, vec![row(1, 50, None, None)]).await;
        let keep = crate::session::kept_sections(&["other".to_owned()]);
        cache.prune(100, keep).await.unwrap();
        let q = derive(cache.next_inputs(100).await.unwrap(), NOW);
        assert_eq!(q.unknown.review_not_known, 1, "the row is still there");
    }
}

/// NEX-39: a PR's place in its native stack.
mod stack {
    use super::*;
    use crate::stack::{Layer, Layers, Place};

    fn place(position: u64) -> Place {
        Place {
            number: 14457,
            size: 7,
            position,
            base_ref: "trunk".into(),
        }
    }

    fn in_stack(updated: i64, stack: Option<Option<Place>>) -> PrRecord {
        let mut p = with_ci(pr(1, 1, "a", updated), None, None);
        p.details.as_mut().unwrap().stack = stack;
        p
    }

    async fn stack_of(cache: &Cache) -> Option<Option<Place>> {
        summary(cache, 1, 1).await.details.unwrap().stack
    }

    /// Adding a PR to a stack does not move its `updatedAt` (cli/cli#14451,
    /// 2026-10-01): the place goes with the details, by fetch start. Not
    /// asked keeps it; an older fetch never replaces it.
    #[tokio::test]
    async fn the_place_moves_with_the_fetch_not_the_update_time() {
        let dir = Dir::new("stack-place");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let at = |t: i64, p: PrRecord| fetch("s", t, true, vec![p]);
        cache
            .record_section_fetch(at(100, in_stack(10, Some(None))))
            .await
            .unwrap();
        assert_eq!(stack_of(&cache).await, Some(None), "read: in no stack");

        // Same `updatedAt`, a later fetch: now in a stack.
        cache
            .record_section_fetch(at(200, in_stack(10, Some(Some(place(4))))))
            .await
            .unwrap();
        assert_eq!(stack_of(&cache).await, Some(Some(place(4))));

        cache
            .record_section_fetch(at(300, in_stack(10, None)))
            .await
            .unwrap();
        assert_eq!(
            stack_of(&cache).await,
            Some(Some(place(4))),
            "not asked keeps it"
        );

        cache
            .record_section_fetch(at(150, in_stack(10, Some(None))))
            .await
            .unwrap();
        assert_eq!(
            stack_of(&cache).await,
            Some(Some(place(4))),
            "an older fetch"
        );
    }

    /// The first fetch inserts the row: its place is stored too.
    #[tokio::test]
    async fn the_first_fetch_stores_the_place() {
        let dir = Dir::new("stack-insert");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch(
                "s",
                100,
                true,
                vec![in_stack(10, Some(Some(place(2))))],
            ))
            .await
            .unwrap();
        assert_eq!(stack_of(&cache).await, Some(Some(place(2))));
    }

    /// A detail read stores the stack's layers; the next one replaces them.
    #[tokio::test]
    async fn a_detail_stores_the_layers() {
        let dir = Dir::new("stack-layers");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let layers = Layers {
            number: 14457,
            size: 7,
            layers: vec![Layer {
                position: 1,
                number: 14450,
                state: PrState::Merged,
                draft: false,
            }],
        };
        let mut d = detail(vec![], vec![]);
        d.pr = in_stack(10, Some(Some(place(2))));
        d.stack_layers = Some(layers.clone());
        cache.record_pr_detail(100, d.clone()).await.unwrap();
        assert_eq!(stored(&cache).await.stack_layers, Some(layers));
        assert_eq!(stack_of(&cache).await, Some(Some(place(2))));

        // Out of the stack: no layers.
        d.pr = in_stack(10, Some(None));
        d.stack_layers = None;
        cache.record_pr_detail(200, d).await.unwrap();
        assert_eq!(stored(&cache).await.stack_layers, None);
        assert_eq!(stack_of(&cache).await, Some(None));
    }

    /// The schema refuses a place the code should never write.
    #[tokio::test]
    async fn the_schema_refuses_a_broken_place() {
        let dir = Dir::new("stack-schema");
        let path = {
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            cache
                .record_section_fetch(fetch("s", 100, true, vec![in_stack(10, Some(None))]))
                .await
                .unwrap();
            cache.path().to_owned()
        };
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        let set = |sql: &str| conn.execute(&format!("UPDATE pull_requests SET {sql}"), []);
        assert!(
            set("stack_number = 5, stack_size = 3, stack_position = 4, stack_base = 'm'").is_err()
        );
        assert!(
            set("stack_number = 5, stack_size = 3, stack_position = 0, stack_base = 'm'").is_err()
        );
        assert!(set("stack_number = 5").is_err(), "all parts or none");
        assert!(set("stack_known = 0, stack_number = 5, stack_size = 3, stack_position = 1, stack_base = 'm'").is_err());
        assert!(
            set("stack_number = 5, stack_size = 3, stack_position = 3, stack_base = 'm'").is_ok()
        );
    }
}

/// NEX-119: whether the viewer has read a PR, as GitHub says.
mod read_by_viewer {
    use super::*;

    fn read(updated: i64, read: Option<Option<bool>>) -> PrRecord {
        let mut p = with_ci(pr(1, 1, "a", updated), None, None);
        p.details.as_mut().unwrap().read_by_viewer = read;
        p
    }

    async fn read_of(cache: &Cache) -> Option<bool> {
        summary(cache, 1, 1).await.details.unwrap().read_by_viewer
    }

    /// Reading a PR does not move its `updatedAt`: the flag goes with
    /// the details, by fetch start. The first fetch stores it; not asked
    /// keeps it; `null` makes it unknown; an older fetch never replaces it.
    #[tokio::test]
    async fn the_flag_moves_with_the_fetch_not_the_update_time() {
        let dir = Dir::new("read-by-viewer");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let at = |t: i64, p: PrRecord| fetch("s", t, true, vec![p]);
        cache
            .record_section_fetch(at(100, read(10, Some(Some(false)))))
            .await
            .unwrap();
        assert_eq!(read_of(&cache).await, Some(false), "the first fetch");

        // Same `updatedAt`, a later fetch: the user read it.
        cache
            .record_section_fetch(at(200, read(10, Some(Some(true)))))
            .await
            .unwrap();
        assert_eq!(read_of(&cache).await, Some(true));

        cache
            .record_section_fetch(at(300, read(10, None)))
            .await
            .unwrap();
        assert_eq!(read_of(&cache).await, Some(true), "not asked keeps it");

        // Older than the last fetch that asked (200), not only than the
        // last fetch (300).
        cache
            .record_section_fetch(at(150, read(10, Some(Some(false)))))
            .await
            .unwrap();
        assert_eq!(read_of(&cache).await, Some(true), "an older fetch");

        cache
            .record_section_fetch(at(400, read(10, Some(None))))
            .await
            .unwrap();
        assert_eq!(read_of(&cache).await, None, "GitHub did not say");
    }

    /// A detail fetch (the PR view, a prefetch) does not ask for the
    /// flag. A list fetch that started just before it, and is written
    /// after it, still says what is newest (the NEX-119 review).
    #[tokio::test]
    async fn a_detail_fetch_does_not_hold_back_the_flag() {
        let dir = Dir::new("read-by-viewer-detail");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let at = |t: i64, p: PrRecord| fetch("s", t, true, vec![p]);
        cache
            .record_section_fetch(at(100, read(10, Some(Some(false)))))
            .await
            .unwrap();
        let mut d = detail(vec![], vec![]);
        d.pr = read(10, None);
        cache.record_pr_detail(150, d).await.unwrap();
        assert_eq!(read_of(&cache).await, Some(false), "the detail keeps it");
        cache
            .record_section_fetch(at(140, read(10, Some(Some(true)))))
            .await
            .unwrap();
        assert_eq!(read_of(&cache).await, Some(true), "newer than 100");
    }

    /// The schema refuses a value the code should never write.
    #[tokio::test]
    async fn the_schema_refuses_another_value() {
        let dir = Dir::new("read-by-viewer-schema");
        let path = {
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            cache
                .record_section_fetch(fetch("s", 100, true, vec![read(10, None)]))
                .await
                .unwrap();
            cache.path().to_owned()
        };
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        let set = |v: &str| conn.execute(&format!("UPDATE pull_requests SET {v}"), []);
        assert!(set("read_by_viewer = 2, read_by_viewer_at_ms = 1").is_err());
        assert!(
            set("read_by_viewer = 0, read_by_viewer_at_ms = NULL").is_err(),
            "a flag without its time"
        );
        assert!(set("read_by_viewer = 0, read_by_viewer_at_ms = 1").is_ok());
        assert!(set("read_by_viewer = NULL").is_ok());
    }
}

/// NEX-150, wall clock: how long the newest search and a PR open wait
/// behind cache work. One thread runs every cache job in order, so a read
/// waits for the write before it. 10,000 PRs with 1.5 KB bodies, 1,000 of
/// them with 12 review comments and 10 commit messages; 8,000 left their
/// section. Words follow Zipf's law, as in prose. Each case queues the work, then the read 5 ms later; prints
/// every sample. Run it alone:
/// `cargo test --release -p ngt-core --lib -- --ignored --exact cache::tests::a_search_waits_behind_cache_work --nocapture`
#[tokio::test]
#[ignore = "wall clock and about a minute of setup: run by hand"]
async fn a_search_waits_behind_cache_work() {
    use crate::cache::{CommitMessage, PrCommits};
    use crate::events::{EventRecord, RepoEvents};
    const NOW: i64 = 1_800_000_000_000;
    const DAY: i64 = 86_400_000;
    const RUNS: usize = 5;
    // 5,000 words; word i is about as common as 1/i (Zipf), as in
    // prose. The search asks for two words of rank 200 and 400: each is
    // in a few hundred PRs.
    let words: Vec<String> = (0..5_000).map(|i| format!("w{i}x")).collect();
    let weights: Vec<f64> = (1..=words.len()).map(|i| 1.0 / i as f64).collect();
    let total: f64 = weights.iter().sum();
    let cumulative: Vec<f64> = weights
        .iter()
        .scan(0.0, |acc, w| {
            *acc += w / total;
            Some(*acc)
        })
        .collect();
    let mut seed: u64 = 7;
    let mut text = move |n: usize| {
        (0..n)
            .map(|_| {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let u = (seed >> 11) as f64 / (1u64 << 53) as f64;
                let i = cumulative.partition_point(|c| *c < u).min(words.len() - 1);
                words[i].clone()
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let setup = Instant::now();
    let dir = Dir::new("search-waits");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut prs: Vec<PrRecord> = (1..=10_000u64)
        .map(|n| {
            let mut p = pr(1 + n % 30, n, &text(8), NOW - n as i64 * 60_000);
            p.body = text(200);
            p
        })
        .collect();
    let gone = prs.split_off(2_000);
    let kept = prs.clone();
    cache
        .record_section_fetch(fetch("s", NOW - DAY, true, prs))
        .await
        .unwrap();
    cache
        .record_section_fetch(fetch("old", NOW - 2 * DAY, true, gone.clone()))
        .await
        .unwrap();
    for p in kept.iter().take(500).chain(gone.iter().take(500)) {
        let mut d = detail(
            vec![],
            (0..3)
                .map(|t| {
                    let mut th = thread(&format!("T_{}_{t}", p.number), false, &[1, 2, 3, 4]);
                    for (i, c) in th.comments.iter_mut().enumerate() {
                        c.db_id = p.number * 100 + t * 10 + i as u64;
                        c.body = text(50);
                    }
                    th
                })
                .collect(),
        );
        d.threads_total = 3;
        d.commits = Some(PrCommits {
            messages: (0..10)
                .map(|i| CommitMessage {
                    oid: format!("{:040x}", p.number * 100 + i),
                    message: text(20),
                })
                .collect(),
            total: 10,
        });
        d.pr = p.clone();
        cache.record_pr_detail(NOW - DAY, d).await.unwrap();
    }
    cache
        .record_section_fetch(fetch("old", NOW - DAY, true, vec![]))
        .await
        .unwrap();
    let path = cache.path().to_owned();
    cache
        .call(|c| {
            c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
                .map_err(|e| crate::Error::cache("checkpoint", e))
        })
        .await
        .unwrap();
    drop(cache);
    wait_until_closed(&path);
    let size = std::fs::metadata(&path).unwrap().len();
    println!(
        "setup {:.0} s, {:.1} MB",
        setup.elapsed().as_secs_f64(),
        size as f64 / 1e6
    );
    // A fresh copy of the cache for each run: a prune changes it.
    let copy = |n: usize| {
        let to = Dir::new(&format!("search-waits-{n}"));
        let file = Cache::file_path(&to.0, &owner(1, "repo").account);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::copy(&path, &file).unwrap();
        let c = Cache::open(&to.0, &owner(1, "repo")).unwrap();
        (to, c)
    };
    let search = |c: &Cache| {
        let c = c.clone();
        async move {
            let at = Instant::now();
            let found = c.search("w200x w400x".into(), 50).await.unwrap();
            assert!(found.total > 0);
            at.elapsed().as_secs_f64() * 1000.0
        }
    };
    let open = |c: &Cache| {
        let c = c.clone();
        async move {
            let at = Instant::now();
            assert!(c.get_pr(id(2, 1)).await.unwrap().is_some());
            at.elapsed().as_secs_f64() * 1000.0
        }
    };
    let (_d, quiet) = copy(0);
    let mut alone = Vec::new();
    for _ in 0..RUNS {
        alone.push((search(&quiet).await, open(&quiet).await));
    }
    println!("alone: search, open ms {alone:.1?}");
    drop(quiet);
    let mut new_events = 0i64;
    for case in [
        "50-PR sync write",
        "daily prune",
        "daily prune, nothing to delete",
        "daily prune, 100 to delete",
        "3,600 events stored",
    ] {
        let mut samples = Vec::new();
        for run in 0..RUNS {
            for read in ["search", "open"] {
                let (_d, c) = copy(run * 2 + usize::from(read == "open") + 1);
                let work = c.clone();
                let mut changed: Vec<PrRecord> = kept[..50].to_vec();
                for p in &mut changed {
                    p.body = text(200);
                    p.updated_at_ms += 1;
                }
                new_events += 1;
                let events: Vec<EventRecord> = (0..3_600)
                    .map(|i: i64| EventRecord {
                        key: format!("activity:{}", new_events * 10_000 + i),
                        repo_db_id: 1,
                        kind: "push".into(),
                        git_ref: "refs/heads/main".into(),
                        before_oid: None,
                        after_oid: None,
                        actor_login: Some("dev".into()),
                        actor_db_id: Some(1),
                        actor_kind: ngt_proto::AuthorKind::Unknown,
                        occurred_at: "2026-09-26T10:00:00Z".into(),
                        occurred_at_ms: NOW - i * (DAY / 40),
                    })
                    .collect();
                if case == "daily prune, 100 to delete" {
                    c.record_section_fetch(fetch("keep", NOW, true, gone[100..].to_vec()))
                        .await
                        .unwrap();
                }
                let at = Instant::now();
                let job = tokio::spawn(async move {
                    match case {
                        "50-PR sync write" => work
                            .record_section_fetch(fetch("s", NOW, true, changed))
                            .await
                            .map(|_| ()),
                        "daily prune" => work
                            .prune(NOW + 400 * DAY, vec!["s".into()])
                            .await
                            .map(|_| ()),
                        "daily prune, nothing to delete" => work
                            .prune(NOW, vec!["s".into()])
                            .await
                            .map(|n| assert_eq!(n, 0)),
                        "daily prune, 100 to delete" => work
                            .prune(NOW + 400 * DAY, vec!["s".into(), "keep".into()])
                            .await
                            .map(|n| assert_eq!(n, 100)),
                        _ => work
                            .record_repo_events(
                                RepoEvents {
                                    repo_db_id: 1,
                                    events,
                                    etag: None,
                                    complete_since_ms: Some(NOW - 90 * DAY),
                                    not_modified: false,
                                    older_cursor: None,
                                },
                                NOW,
                                NOW,
                            )
                            .await
                            .map(|_| ()),
                    }
                    .unwrap();
                    at.elapsed().as_secs_f64() * 1000.0
                });
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                let waited = if read == "search" {
                    search(&c).await
                } else {
                    open(&c).await
                };
                let took = job.await.unwrap();
                samples.push((read, took, waited));
            }
        }
        for (read, took, waited) in &samples {
            println!("{case}: work {took:.0} ms, {read} after 5 ms took {waited:.0} ms");
        }
    }
}

/// NEX-114, wall clock: a cache after months of use. 30 repos in my
/// world, 90 days of events (40 a day each, about 108,000), 30 days of
/// landed commits (10 a day each) with 3 runs each, 10,000 PRs of which
/// 8,000 left their section. Prints the file size and each read's median
/// and p95; fails only when a read takes over 100 ms (the cold start
/// budget). Run it alone:
/// `cargo test --release -p ngt-core --lib -- --ignored --exact cache::tests::an_old_busy_cache_reads_fast --nocapture`
#[tokio::test]
#[ignore = "wall clock and about a minute of setup: run by hand"]
async fn an_old_busy_cache_reads_fast() {
    use crate::events::{EventRecord, RepoEvents};
    use crate::landed::{EventState, LandedCommit, PrLink, RepoLanded, WorkflowRun};
    const NOW: i64 = 1_800_000_000_000;
    const DAY: i64 = 86_400_000;
    const REPOS: u64 = 30;
    let dir = Dir::new("old-busy");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut prs: Vec<PrRecord> = (1..=10_000u64)
        .map(|n| {
            pr(
                1 + n % REPOS,
                n,
                "Fix the session token refresh",
                NOW - n as i64 * 60_000,
            )
        })
        .collect();
    let gone = prs.split_off(2_000);
    cache
        .record_section_fetch(fetch("s", NOW - DAY, true, prs))
        .await
        .unwrap();
    cache
        .record_section_fetch(fetch("old", NOW - 2 * DAY, true, gone))
        .await
        .unwrap();
    cache
        .record_section_fetch(fetch("old", NOW - DAY, true, vec![]))
        .await
        .unwrap();
    for repo in 1..=REPOS {
        let id = |i: i64| format!("activity:{}", repo as i64 * 1_000_000 + i);
        let events: Vec<EventRecord> = (0..90 * 40)
            .map(|i: i64| EventRecord {
                key: id(i),
                repo_db_id: repo,
                kind: if i % 4 == 0 {
                    "push".into()
                } else {
                    "branch_creation".into()
                },
                git_ref: if i % 4 == 0 {
                    "refs/heads/main".into()
                } else {
                    format!("refs/heads/f{i}")
                },
                before_oid: Some(format!("{:040}", i + 1)),
                after_oid: Some(format!("{i:040}")),
                actor_login: Some(format!("dev{}", i % 25)),
                actor_db_id: Some((i % 25) as u64 + 1),
                actor_kind: ngt_proto::AuthorKind::Unknown,
                occurred_at: "2026-09-26T10:00:00Z".into(),
                occurred_at_ms: NOW - i * (DAY / 40),
            })
            .collect();
        cache
            .record_repo_events(
                RepoEvents {
                    repo_db_id: repo,
                    events,
                    etag: None,
                    complete_since_ms: Some(NOW - 90 * DAY),
                    not_modified: false,
                    older_cursor: None,
                },
                NOW,
                NOW,
            )
            .await
            .unwrap();
        // The pushes of the last 30 days landed, one commit each.
        let landed: Vec<i64> = (0..30 * 40).filter(|i| i % 4 == 0).collect();
        let sha = |i: i64| format!("{:040x}", repo as i64 * 1_000_000 + i);
        cache
            .record_landed(
                RepoLanded {
                    repo_db_id: repo,
                    branch: Some("main".into()),
                    commits: landed
                        .iter()
                        .map(|&i| LandedCommit {
                            oid: sha(i),
                            event_key: id(i),
                            position: 0,
                            headline: format!("Land change {i}"),
                            author_login: Some(format!("dev{}", i % 25)),
                            pr: PrLink::Pr(i as u64 + 1),
                            pr_facts: None,
                            reverts: None,
                        })
                        .collect(),
                    events: landed.iter().map(|&i| (id(i), EventState::Done)).collect(),
                    runs: landed
                        .iter()
                        .flat_map(|&i| {
                            (1..=3u64).map(move |w| WorkflowRun {
                                run_id: (repo * 10_000_000 + i as u64) * 10 + w,
                                workflow_id: w,
                                name: format!("ci{w}"),
                                event: "push".into(),
                                head_sha: format!("{:040x}", repo as i64 * 1_000_000 + i),
                                status: "completed".into(),
                                conclusion: Some(
                                    if i % 40 == 0 { "failure" } else { "success" }.into(),
                                ),
                                attempt: 1,
                                created_at_ms: NOW - i * (DAY / 40) + 60_000,
                                started_at_ms: None,
                                updated_at_ms: None,
                            })
                        })
                        .collect(),
                    // NEX-316: a chain and whole runs lists, so the
                    // Health walk and red streaks read what a real cache
                    // holds.
                    push: Some(crate::landed::RunsRead {
                        etag: None,
                        since_ms: Some(NOW - 31 * DAY),
                    }),
                    queue: Some(crate::landed::RunsRead {
                        etag: None,
                        since_ms: Some(NOW - 31 * DAY),
                    }),
                    runs_full: true,
                    chain: Some(crate::landed::ChainUpdate {
                        reset: false,
                        cut_above: None,
                        rows: landed.iter().map(|&i| (sha(i), 10_000 - i)).collect(),
                    }),
                    releases: None,
                    frontier: crate::landed::Frontier::Keep,
                    chain_below: None,
                    sizes: Vec::new(),
                    closes: Default::default(),
                    run_facts: Default::default(),
                    rollups: Default::default(),
                },
                NOW,
                NOW,
            )
            .await
            .unwrap();
    }
    let size = |p: &std::path::Path| std::fs::metadata(p).map_or(0, |m| m.len());
    let db = cache.path().to_owned();
    let wal = db.with_extension("db-wal");
    eprintln!(
        "file: {:.1} MB (+ {:.1} MB WAL)",
        size(&db) as f64 / 1e6,
        size(&wal) as f64 / 1e6
    );
    // A cache in use was opened many times, and each open records the
    // planner's statistics (`PRAGMA optimize`). Read it as after a
    // restart: without them the planner guesses (NEX-219).
    drop(cache);
    wait_until_closed(&db);
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let world: Vec<u64> = (1..=REPOS).collect();
    let mut slow = Vec::new();
    macro_rules! time {
        ($name:expr, $read:expr) => {{
            let mut t = Vec::new();
            for _ in 0..20 {
                let start = Instant::now();
                let _ = $read.await.unwrap();
                t.push(start.elapsed());
            }
            t.sort();
            let (median, p95) = (t[10], t[18]);
            eprintln!("{:<28} median {:>8.2?}  p95 {:>8.2?}", $name, median, p95);
            if p95.as_millis() >= 100 {
                slow.push($name);
            }
        }};
    }
    time!("list, first 50", cache.section("s".into(), 50));
    time!("next inputs", cache.next_inputs(crate::session::LIST_LIMIT));
    let feed = |since: i64| crate::events::Filter {
        limit: crate::events::FEED_LIMIT,
        repo: None,
        actor: None,
        kinds: vec![],
        since: crate::events::Since::Ago(std::time::Duration::from_millis(since as u64)),
    };
    let window = |since: i64| read::Window {
        since_ms: Some(NOW - since),
        after: None,
        marks: Default::default(),
        // The heat's four weeks are read with each feed (NEX-263).
        now_ms: NOW,
    };
    time!(
        "activity, 1 day",
        cache.event_feed(feed(DAY), window(DAY), world.clone())
    );
    time!(
        "activity, 7 days",
        cache.event_feed(feed(7 * DAY), window(7 * DAY), world.clone())
    );
    time!(
        "activity, 90 days",
        cache.event_feed(feed(90 * DAY), window(90 * DAY), world.clone())
    );
    let landed = |days: u64| crate::landed::Filter {
        limit: crate::landed::FEED_LIMIT,
        repo: None,
        since: crate::events::Since::Ago(std::time::Duration::from_secs(days * 86_400)),
    };
    time!(
        "landed, 1 day",
        cache.landed_feed(landed(1), NOW - DAY, NOW, world.clone(), true)
    );
    time!(
        "landed, 30 days",
        cache.landed_feed(landed(30), NOW - 30 * DAY, NOW, world.clone(), true)
    );
    time!(
        "CI board",
        cache.ci_board(world.clone(), None, crate::session::LIST_LIMIT, NOW)
    );
    time!("search \"token\"", cache.search("token".into(), 50));
    // NEX-159: read after each sync and each event read.
    time!("completion values", cache.completion_values(NOW));
    assert!(slow.is_empty(), "over 100 ms at p95: {slow:?}");
}

/// A cache like an agent user's: `prs` open PRs over 10 repos in section
/// `s`, each with a body of `body_kb` KB and a whole file list of 8 of
/// its repo's 200 paths: the next PR of its repo shares 5 of them. The
/// first `mine` are mine (`:next`), each with a stored detail: 10
/// checks, 5 threads of 3 comments, a review.
async fn agent_cache(dir: &Dir, prs: u64, mine: u64, body_kb: usize) -> Cache {
    use crate::next::Source;
    const REPOS: u64 = 10;
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    // Markdown with a code block, as agents write; the same paragraph
    // again keeps the FTS indexes small.
    let para = "## Summary\n\nThis change moves the session token refresh \
                into the worker and adds `retry` with a backoff.\n\n```rust\n\
                fn refresh(t: &Token) -> Result<()> { t.renew() }\n```\n\n";
    let body = if body_kb == 0 {
        String::new()
    } else {
        para.repeat(body_kb * 1024 / para.len() + 1)
    };
    let head = |n: u64| format!("{n:040x}");
    let record = |n: u64| {
        let mut p = on_base(1 + n % REPOS, n, &head(n), "main", n as i64 * 1_000);
        p.title = format!("Fix the session token refresh, part {n}");
        p.body = body.clone();
        p
    };
    let all: Vec<PrRecord> = (1..=prs).map(record).collect();
    let my: Vec<PrRecord> = all.iter().take(mine as usize).cloned().collect();
    cache
        .record_section_fetch(fetch("s", 100, true, all))
        .await
        .unwrap();
    cache
        .record_section_fetch(fetch(&Source::Mine.section().key, 100, true, my.clone()))
        .await
        .unwrap();
    for p in my {
        let n = p.number;
        let mut d = detail(
            (0..10)
                .map(|c| check(&format!("run:{n}{c:02}"), "SUCCESS"))
                .collect(),
            (0..5)
                .map(|t| {
                    let ids: Vec<u64> = (0..3).map(|c| n * 100 + t * 3 + c).collect();
                    thread(&format!("T_{n}_{t}"), t % 2 == 0, &ids)
                })
                .collect(),
        );
        d.pr = p;
        cache.record_pr_detail(200, d).await.unwrap();
    }
    let lists: Vec<(String, crate::files::FileList)> = (1..=prs)
        .map(|n| {
            let paths: Vec<String> = (0..8)
                .map(|k| {
                    let f = (n / REPOS * 3 + k) % 200;
                    format!("src/m{}/f{f}.rs", f / 20)
                })
                .collect();
            let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
            (
                format!("PR_{}_{n}", 1 + n % REPOS),
                file_list(&head(n), "main", &refs, 8, 300),
            )
        })
        .collect();
    assert_eq!(cache.record_pr_files(lists).await.unwrap(), prs as usize);
    cache
}

/// Wall clock: the list and `:next` reads of a cache with agent PRs:
/// 1,000 PRs with 30 KB bodies, 50 of them mine, and the same with
/// empty bodies. Prints each read's median and p95, and the median of a
/// sync that changes each PR's facts but not its body. Run it alone,
/// before and after a change:
/// `cargo test --release -p ngt-core --lib -- --ignored --exact cache::tests::agent_bodies_stay_out_of_list_reads --nocapture`
#[tokio::test]
#[ignore = "wall clock: run by hand"]
async fn agent_bodies_stay_out_of_list_reads() {
    for body_kb in [30, 0] {
        let dir = Dir::new(&format!("agent-bodies-{body_kb}"));
        let cache = agent_cache(&dir, 1_000, 50, body_kb).await;
        let db = cache.path().to_owned();
        eprintln!(
            "bodies {body_kb} KB, file: {:.1} MB",
            std::fs::metadata(&db).map_or(0, |m| m.len()) as f64 / 1e6
        );
        // Read as after a restart, with the planner's statistics (NEX-219).
        drop(cache);
        wait_until_closed(&db);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        macro_rules! time {
            ($name:expr, $read:expr) => {{
                let mut t = Vec::new();
                for _ in 0..40 {
                    let start = Instant::now();
                    let _ = $read.await.unwrap();
                    t.push(start.elapsed());
                }
                t.sort();
                eprintln!(
                    "  {:<26} median {:>8.2?}  p95 {:>8.2?}",
                    $name, t[20], t[37]
                );
            }};
        }
        let limit = crate::session::LIST_LIMIT;
        time!("section, 1,000 rows", cache.section("s".into(), limit));
        time!("next inputs", cache.next_inputs(limit));
        time!("overlap map", cache.overlap(None, 0));
        time!("PR view", cache.get_pr(id(2, 1)));
        time!("search, 200 hits", cache.search("token".into(), 200));
        // A sync that moves each PR's `updatedAt` and keeps its body.
        let listed = cache.section("s".into(), limit).await.unwrap().prs;
        let body = cache.get_pr(id(2, 1)).await.unwrap().unwrap().body;
        let mut t = Vec::new();
        for round in 1..=9 {
            let prs: Vec<PrRecord> = listed
                .iter()
                .map(|s| {
                    let n = s.id.number;
                    let mut p = on_base(s.id.repo_db_id, n, &format!("{n:040x}"), "main", 0);
                    p.updated_at_ms = n as i64 * 1_000 + round;
                    p.title = format!("Fix the session token refresh, part {n}");
                    p.body = body.clone();
                    p
                })
                .collect();
            let start = Instant::now();
            cache
                .record_section_fetch(fetch("s", 100 + round, true, prs))
                .await
                .unwrap();
            t.push(start.elapsed());
        }
        t.sort();
        eprintln!("  {:<26} median {:>8.2?}", "sync, facts only", t[4]);
        // The upgrade from step 57 moves every body once, and the list
        // read after it.
        drop(cache);
        wait_until_closed(&db);
        Connection::open(&db)
            .unwrap()
            .execute_batch(UNDO_58)
            .unwrap();
        let start = Instant::now();
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        eprintln!("  {:<26} {:>8.2?}", "upgrade from step 57", start.elapsed());
        time!("section after upgrade", cache.section("s".into(), limit));
    }
}

/// The PR as the PR view reads it, whole row with its body, against a
/// summary from a read that leaves the body out. Only a list's own
/// fields may differ.
async fn assert_same_as_view(cache: &Cache, listed: &PrSummary) {
    let mut full = cache
        .get_pr(listed.id.clone())
        .await
        .unwrap()
        .expect("a stored PR")
        .summary;
    full.seen_ms = listed.seen_ms;
    assert_eq!(&full, listed, "{:?}", listed.id);
}

/// The reads without the body give what the whole row gives: the list's
/// summaries, `:next`'s rows and details, a PR's overlap, and the
/// `doctor --verify` sample.
#[tokio::test]
async fn reads_without_the_body_give_the_same_prs() {
    use crate::next::Source;
    let dir = Dir::new("lean-same");
    let cache = agent_cache(&dir, 40, 12, 4).await;
    let limit = crate::session::LIST_LIMIT;
    let list = cache.section("s".into(), limit).await.unwrap().prs;
    assert_eq!(list.len(), 40);
    for pr in &list {
        assert_same_as_view(&cache, pr).await;
    }
    let next = cache.next_inputs(limit).await.unwrap();
    assert_eq!(next.mine.len(), 12);
    assert_eq!(
        next.mine,
        cache
            .section(Source::Mine.section().key, limit)
            .await
            .unwrap()
            .prs
    );
    assert_eq!(next.details.len(), 12);
    for pr in &next.mine {
        let mut detail = cache.get_pr(pr.id.clone()).await.unwrap().unwrap().detail;
        // `:next` reads no check medians: it shows none.
        if let Some(d) = detail.as_mut() {
            d.check_medians.clear();
        }
        assert_eq!(next.details.get(&pr.id), detail.as_ref(), "{:?}", pr.id);
    }
    let overlap = cache.get_pr(id(2, 1)).await.unwrap().unwrap().overlap;
    let with = overlap.expect("an open PR with files").with;
    assert!(!with.is_empty());
    for (pr, _) in &with {
        assert_same_as_view(&cache, pr).await;
    }
    let conn = Connection::open(cache.path()).unwrap();
    let recent = read::recent_prs(&conn, &Host::github_com(), 100).unwrap();
    assert_eq!(recent.len(), 40);
    for (_, pr) in &recent {
        assert_same_as_view(&cache, pr).await;
    }
}

/// The `:next` read takes no check history: it reads a detail for each
/// of my PRs and shows no median. The read of one PR's medians was
/// 12,000 rows in a repo with much CI, for each PR, while the session
/// loop waited. The PR view's read must still take them.
#[tokio::test]
async fn the_next_read_takes_no_check_history() {
    let dir = Dir::new("next-no-medians");
    let cache = agent_cache(&dir, 20, 5, 1).await;
    let limit = crate::session::LIST_LIMIT;
    let before = cache.next_inputs(limit).await.unwrap();
    let mine = before.details.keys().next().unwrap().clone();
    let conn = Connection::open(cache.path()).unwrap();
    conn.execute_batch("DROP TABLE check_history;").unwrap();
    assert!(
        cache.get_pr(mine).await.is_err(),
        "the probe must break a read of the medians"
    );
    let next = cache.next_inputs(limit).await.unwrap();
    assert_eq!((next.mine.len(), next.details.len()), (5, 5));
    assert!(
        next.details.values().all(|d| d.check_medians.is_empty()),
        "not read, so none"
    );
}

/// The list reads never take the body: agent PR bodies of 10 to 60 KB
/// made each list read megabytes of overflow pages. A body that is not
/// text breaks each read that takes it; the PR view's read must break.
/// The list reads take no page of `pr_bodies` either (step 58).
#[tokio::test]
async fn list_reads_do_not_take_the_body() {
    let dir = Dir::new("lean-guard");
    let cache = agent_cache(&dir, 20, 5, 1).await;
    let conn = Connection::open(cache.path()).unwrap();
    // Every body but repo 2's #1 cannot be read, so the PR view of #1
    // reads its overlap with #11, whose body is broken. The search
    // indexes keep the old text: this connection writes without them.
    conn.execute_batch(
        "DROP TRIGGER pr_body_au;
         UPDATE pr_bodies SET body = CAST(X'FF00' AS TEXT)
         WHERE pr_pk NOT IN (SELECT pk FROM pull_requests WHERE repo_db_id = 2 AND number = 1);",
    )
    .unwrap();
    let limit = crate::session::LIST_LIMIT;
    assert!(
        cache.get_pr(id(2, 11)).await.is_err(),
        "the probe must break a read of the body"
    );
    let overlap = cache.get_pr(id(2, 1)).await.unwrap().unwrap().overlap;
    assert!(
        overlap.is_some_and(|o| !o.with.is_empty()),
        "the overlap read takes no body"
    );
    assert_eq!(
        cache.section("s".into(), limit).await.unwrap().prs.len(),
        20
    );
    let next = cache.next_inputs(limit).await.unwrap();
    assert_eq!((next.mine.len(), next.details.len()), (5, 5));
    assert_eq!(cache.overlap(None, 0).await.unwrap().prs, 20);
    assert_eq!(
        read::recent_prs(&conn, &Host::github_com(), 100)
            .unwrap()
            .len(),
        20
    );
    // Without the body's table, every list read still works.
    conn.execute_batch("DROP TRIGGER pr_body_ai; DROP TRIGGER pr_body_ad; DROP TABLE pr_bodies;")
        .unwrap();
    assert!(
        cache.get_pr(id(2, 1)).await.is_err(),
        "the probe must break a read of the body's table"
    );
    assert_eq!(
        cache.section("s".into(), limit).await.unwrap().prs.len(),
        20
    );
    let next = cache.next_inputs(limit).await.unwrap();
    assert_eq!((next.mine.len(), next.details.len()), (5, 5));
    assert_eq!(cache.overlap(None, 0).await.unwrap().prs, 20);
    assert_eq!(
        read::recent_prs(&conn, &Host::github_com(), 100)
            .unwrap()
            .len(),
        20
    );
}

/// Two processes open a cache from before step 58 at once. The second
/// waits for the first one's write lock; once it has the lock it sees
/// the step applied and runs it not again (review of #434: it failed
/// with "no such trigger").
#[test]
fn a_migration_that_waited_for_the_lock_does_not_run_a_step_again() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static WAITING: AtomicBool = AtomicBool::new(false);
    fn wait(_: i32) -> bool {
        WAITING.store(true, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(1));
        true
    }
    let dir = Dir::new("migrate-race");
    let path = Cache::open(&dir.0, &owner(1, "repo"))
        .unwrap()
        .path()
        .to_owned();
    wait_until_closed(&path);
    let first = Connection::open(&path).unwrap();
    first.execute_batch(UNDO_58).unwrap();
    first.execute_batch("BEGIN IMMEDIATE").unwrap();
    let second = std::thread::spawn({
        let path = path.clone();
        move || {
            let mut conn = Connection::open(&path).unwrap();
            conn.busy_handler(Some(wait)).unwrap();
            schema::migrate(&mut conn)
        }
    });
    let end = Instant::now() + std::time::Duration::from_secs(30);
    while !WAITING.load(Ordering::SeqCst) {
        assert!(Instant::now() < end, "the second migration never waited");
        std::thread::yield_now();
    }
    first.execute_batch(schema::STEPS[57]).unwrap();
    first
        .execute_batch(&format!(
            "PRAGMA user_version = {}; COMMIT;",
            schema::STEPS.len()
        ))
        .unwrap();
    second
        .join()
        .unwrap()
        .expect("the second migration sees the step applied");
    let version: i64 = first
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, schema::STEPS.len() as i64);
}

/// What a reader sees of each PR: the PR views, search hits and list
/// rows, before and after an upgrade.
async fn body_views(
    cache: &Cache,
    queries: &[&str],
) -> (Vec<PrView>, Vec<crate::search::Found>, Vec<PrSummary>) {
    let limit = crate::session::LIST_LIMIT;
    let mut list = cache.section("s".into(), limit).await.unwrap().prs;
    list.extend(cache.next_inputs(limit).await.unwrap().mine);
    let mut views = Vec::new();
    for pr in &list {
        views.push(cache.get_pr(pr.id.clone()).await.unwrap().unwrap());
    }
    let mut found = Vec::new();
    for q in queries {
        let f = cache.search((*q).into(), 200).await.unwrap();
        assert!(f.total > 0, "{q} finds a PR");
        found.push(f);
    }
    (views, found, list)
}

/// Step 58 moves each body out of the PR row into `pr_bodies`. A cache
/// from before it upgrades with the same PR views, search hits and list
/// rows, and search follows a body that changes after the upgrade.
#[tokio::test]
async fn bodies_move_to_their_own_table_in_the_upgrade() {
    let dir = Dir::new("body-upgrade");
    let cache = agent_cache(&dir, 30, 6, 2).await;
    // Bodies with their own words, none, and accents.
    let odd: Vec<PrRecord> = [
        (1u64, "walrus migration notes"),
        (2, ""),
        (3, "naïve café refactor"),
    ]
    .into_iter()
    .map(|(n, body)| {
        let mut p = on_base(
            1 + n % 10,
            n,
            &format!("{n:040x}"),
            "main",
            n as i64 * 1_000 + 1,
        );
        p.title = format!("Fix the session token refresh, part {n}");
        p.body = body.into();
        p
    })
    .collect();
    cache
        .record_section_fetch(fetch("t", 200, true, odd))
        .await
        .unwrap();
    let queries = [
        "walrus",
        "naive cafe",
        "token",
        "fresh",
        "part",
        "retry backoff",
    ];
    let before = body_views(&cache, &queries).await;
    assert_eq!(before.0.len(), 36);
    assert!(before.0.iter().any(|v| v.body.is_empty()));
    let path = cache.path().to_owned();
    drop(cache);
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(UNDO_58).unwrap();
    let old: (i64, i64) = conn
        .query_row(
            "SELECT count(*), count(*) FILTER (WHERE body <> '') FROM pull_requests",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(old, (30, 29), "the old shape holds the bodies");
    drop(conn);

    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let after = body_views(&cache, &queries).await;
    // An older cache kept no CI state with a detail (step 61): unknown.
    let mut before_61 = before.0.clone();
    for v in &mut before_61 {
        if let Some(d) = v.detail.as_mut() {
            d.ci_state = None;
        }
    }
    assert_eq!(after.0, before_61, "the PR views");
    assert_eq!(after.1, before.1, "the search hits");
    assert_eq!(after.2, before.2, "the list rows");
    let conn = Connection::open(&path).unwrap();
    let moved: i64 = conn
        .query_row("SELECT count(*) FROM pr_bodies", [], |r| r.get(0))
        .unwrap();
    assert_eq!(moved, 29, "an empty body has no row");
    assert!(
        conn.prepare("SELECT body FROM pull_requests").is_err(),
        "the PR row holds no body"
    );
    let check: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(check, "ok");
    for index in ["pr_fts", "pr_trigram"] {
        conn.execute(
            &format!("INSERT INTO {index} ({index}, rank) VALUES ('integrity-check', 1)"),
            [],
        )
        .unwrap();
    }
    // A body that changes after the upgrade.
    let mut p = on_base(2, 1, &format!("{:040x}", 1), "main", 5_000);
    p.title = "Fix the session token refresh, part 1".into();
    p.body = "heron sightings".into();
    cache
        .record_section_fetch(fetch("t", 300, true, vec![p]))
        .await
        .unwrap();
    let numbers = |f: crate::search::Found| {
        f.hits
            .into_iter()
            .map(|h| h.pr.id.number)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        numbers(cache.search("heron".into(), 10).await.unwrap()),
        [1]
    );
    assert_eq!(cache.search("walrus".into(), 10).await.unwrap().total, 0);
    // A pruned PR takes its body and its search terms with it.
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         DELETE FROM pull_requests WHERE repo_db_id = 2 AND number = 1;",
    )
    .unwrap();
    assert_eq!(cache.search("heron".into(), 10).await.unwrap().total, 0);
    let bodies = || -> i64 {
        conn.query_row("SELECT count(*) FROM pr_bodies", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(bodies(), moved - 1);
    let check = || {
        for index in ["pr_fts", "pr_trigram"] {
            conn.execute(
                &format!("INSERT INTO {index} ({index}, rank) VALUES ('integrity-check', 1)"),
                [],
            )
            .unwrap();
        }
    };
    check();
    // A repo that goes takes its PRs (#3, #13, #23), their bodies and
    // their search terms.
    assert_eq!(
        cache.search("naive cafe".into(), 10).await.unwrap().total,
        1
    );
    conn.execute("DELETE FROM repos WHERE repo_db_id = 4", [])
        .unwrap();
    assert_eq!(bodies(), moved - 4);
    assert_eq!(
        cache.search("naive cafe".into(), 10).await.unwrap().total,
        0
    );
    check();
}

/// A body is written only when it changed (step 58): a sync that changes
/// a PR's facts, or reads an older PR, leaves its body row and search
/// terms alone. A newer body replaces it, and search finds the new text,
/// not the old. A newer empty body removes the row.
#[tokio::test]
async fn a_body_is_written_only_when_it_changes() {
    let dir = Dir::new("body-writes");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let with_body = |n: u64, updated: i64, body: &str| {
        let mut p = with_ci(
            pr(1, n, "Fix the parser", updated),
            Some(CiState::Success),
            None,
        );
        p.body = body.into();
        p
    };
    cache
        .record_section_fetch(fetch(
            "s",
            100,
            true,
            vec![with_body(1, 10, "walrus notes"), with_body(2, 10, "")],
        ))
        .await
        .unwrap();
    // Count each write of a body row from here on.
    let conn = Connection::open(cache.path()).unwrap();
    conn.execute_batch(
        "CREATE TABLE body_writes (pr_pk INTEGER, kind TEXT);
         CREATE TRIGGER body_w_i AFTER INSERT ON pr_bodies
           BEGIN INSERT INTO body_writes VALUES (new.pr_pk, 'insert'); END;
         CREATE TRIGGER body_w_u AFTER UPDATE ON pr_bodies
           BEGIN INSERT INTO body_writes VALUES (new.pr_pk, 'update'); END;
         CREATE TRIGGER body_w_d AFTER DELETE ON pr_bodies
           BEGIN INSERT INTO body_writes VALUES (old.pr_pk, 'delete'); END;",
    )
    .unwrap();
    let writes = || -> i64 {
        conn.query_row("SELECT count(*) FROM body_writes", [], |r| r.get(0))
            .unwrap()
    };
    let body = |n: u64| {
        let cache = &cache;
        async move { cache.get_pr(id(1, n)).await.unwrap().unwrap().body }
    };
    let found = |q: &'static str| {
        let cache = &cache;
        async move {
            let hits = cache.search(q.into(), 10).await.unwrap().hits;
            hits.into_iter().map(|h| h.pr.id.number).collect::<Vec<_>>()
        }
    };
    // Facts change, the bodies do not.
    let mut facts = with_body(1, 20, "walrus notes");
    facts.title = "Fix the lexer".into();
    facts.comments_count = 4;
    cache
        .record_section_fetch(fetch(
            "s",
            200,
            true,
            vec![facts.clone(), with_body(2, 20, "")],
        ))
        .await
        .unwrap();
    let mut d = detail(vec![check("run:1", "SUCCESS")], vec![]);
    d.pr = facts;
    cache.record_pr_detail(300, d).await.unwrap();
    assert_eq!(writes(), 0, "an unchanged body is not written");
    assert_eq!(found("lexer").await, [1], "the new title is found");
    assert_eq!(found("walrus").await, [1], "with the body it keeps");
    // An older read with another body keeps the stored one.
    cache
        .record_section_fetch(fetch("s", 400, true, vec![with_body(1, 5, "otter")]))
        .await
        .unwrap();
    assert_eq!((writes(), body(1).await), (0, "walrus notes".to_owned()));
    // A newer body replaces it.
    cache
        .record_section_fetch(fetch("s", 500, true, vec![with_body(1, 30, "otter notes")]))
        .await
        .unwrap();
    assert_eq!(body(1).await, "otter notes");
    assert_eq!(found("otter").await, [1]);
    assert_eq!(
        found("walrus").await,
        Vec::<u64>::new(),
        "the old text left the index"
    );
    // A first body inserts a row; a newer empty body removes it.
    cache
        .record_section_fetch(fetch(
            "s",
            600,
            true,
            vec![with_body(1, 40, ""), with_body(2, 40, "heron")],
        ))
        .await
        .unwrap();
    assert_eq!(
        (body(1).await, body(2).await),
        (String::new(), "heron".to_owned())
    );
    assert_eq!(found("otter").await, Vec::<u64>::new());
    assert_eq!(found("heron").await, [2]);
    let kinds: Vec<(i64, String)> = conn
        .prepare("SELECT p.number, w.kind FROM body_writes w JOIN pull_requests p ON p.pk = w.pr_pk ORDER BY w.rowid")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        kinds,
        [
            // The newer body came with another title (NEX-309).
            (1, "delete".to_owned()),
            (1, "insert".to_owned()),
            (1, "delete".to_owned()),
            (2, "insert".to_owned())
        ]
    );
    for index in ["pr_fts", "pr_trigram"] {
        conn.execute(
            &format!("INSERT INTO {index} ({index}, rank) VALUES ('integrity-check', 1)"),
            [],
        )
        .unwrap();
    }
}

/// NEX-309: a title and a body that change together write the old body's
/// search terms once, not twice: the body row goes before the title
/// changes and comes back after. Every path leaves both indexes equal to
/// the stored text.
#[tokio::test]
async fn a_title_and_body_change_keeps_the_indexes_equal_to_the_text() {
    let dir = Dir::new("title-and-body");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let store = async |at: i64, title: &str, body: &str| {
        let mut p = pr(1, 1, title, at);
        p.body = body.into();
        cache
            .record_section_fetch(fetch("s", at, true, vec![p]))
            .await
            .unwrap();
    };
    store(10, "alpha", "walrus").await;
    let conn = Connection::open(cache.path()).unwrap();
    conn.execute_batch(
        "CREATE TABLE body_writes (kind TEXT);
         CREATE TRIGGER body_w_i AFTER INSERT ON pr_bodies
           BEGIN INSERT INTO body_writes VALUES ('insert'); END;
         CREATE TRIGGER body_w_u AFTER UPDATE ON pr_bodies
           BEGIN INSERT INTO body_writes VALUES ('update'); END;
         CREATE TRIGGER body_w_d AFTER DELETE ON pr_bodies
           BEGIN INSERT INTO body_writes VALUES ('delete'); END;",
    )
    .unwrap();
    let mut old = ("alpha", "walrus");
    let steps: [(&str, &str, &str, &[&str]); 9] = [
        ("title only", "bravo", "walrus", &[]),
        ("body only", "bravo", "otter", &["update"]),
        ("both", "charlie", "heron", &["delete", "insert"]),
        ("neither", "charlie", "heron", &[]),
        ("body removed", "charlie", "", &["delete"]),
        ("body added", "charlie", "badger", &["insert"]),
        ("title, body removed", "delta", "", &["delete"]),
        ("title, no body", "echo", "", &[]),
        ("title, body added", "foxtrot", "marmot", &["insert"]),
    ];
    for (i, (what, title, body, wrote)) in steps.into_iter().enumerate() {
        store(20 + i as i64, title, body).await;
        let kinds: Vec<String> = conn
            .prepare("SELECT kind FROM body_writes ORDER BY rowid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(kinds, wrote, "{what}");
        conn.execute("DELETE FROM body_writes", []).unwrap();
        let view = cache.get_pr(id(1, 1)).await.unwrap().unwrap();
        assert_eq!((view.summary.title.as_str(), &*view.body), (title, body));
        for index in ["pr_fts", "pr_trigram"] {
            // `rank = 1` compares the terms with the stored text.
            conn.execute(
                &format!("INSERT INTO {index} ({index}, rank) VALUES ('integrity-check', 1)"),
                [],
            )
            .unwrap_or_else(|e| panic!("{what}: {index}: {e}"));
            let hits = |term: &str| -> i64 {
                conn.query_row(
                    &format!("SELECT count(*) FROM {index} WHERE {index} MATCH ?1"),
                    [term],
                    |r| r.get(0),
                )
                .unwrap()
            };
            for now in [title, body].into_iter().filter(|t| !t.is_empty()) {
                assert_eq!(hits(now), 1, "{what}: {index}: {now}");
            }
            for (was, now) in [(old.0, title), (old.1, body)] {
                if !was.is_empty() && was != now {
                    assert_eq!(hits(was), 0, "{what}: {index}: {was}");
                }
            }
        }
        old = (title, body);
    }
    // An older read changes neither, also with another title and body.
    store(5, "golf", "lynx").await;
    let view = cache.get_pr(id(1, 1)).await.unwrap().unwrap();
    assert_eq!(
        (view.summary.title.as_str(), &*view.body),
        ("foxtrot", "marmot")
    );
}

/// NEX-162: richer landed and activity rows, from stored facts only.
mod flow_rows {
    use super::*;
    use crate::events::{EventRecord, RepoEvents};
    use crate::landed::{
        EventState, LandedCommit, PrFacts, PrLink, RepoLanded, RollupRead, RollupsRead, WorkflowRun,
    };

    const T: i64 = 1_790_000_000_000;

    fn oid(c: char) -> String {
        c.to_string().repeat(40)
    }

    fn ev(id: u64, kind: &str, git_ref: &str, after: char) -> EventRecord {
        EventRecord {
            key: format!("activity:{id}"),
            repo_db_id: 1,
            kind: kind.into(),
            git_ref: git_ref.into(),
            before_oid: Some(oid('0')),
            after_oid: Some(oid(after)),
            actor_login: Some("lena".into()),
            actor_db_id: Some(7),
            actor_kind: ngt_proto::AuthorKind::Unknown,
            occurred_at: "2026-09-21T10:00:00Z".into(),
            occurred_at_ms: T - id as i64 * 60_000,
        }
    }

    fn commit(id: u64, c: char, position: u32, pr: PrLink, title: Option<&str>) -> LandedCommit {
        LandedCommit {
            oid: oid(c),
            event_key: format!("activity:{id}"),
            position,
            headline: format!("Merge pull request from {c}"),
            author_login: Some("lena".into()),
            pr,
            pr_facts: title.map(|t| PrFacts {
                title: t.into(),
                author_login: Some("sam".into()),
                author_kind: ngt_proto::AuthorKind::User,
            }),
            reverts: None,
        }
    }

    fn run(
        id: u64,
        workflow: u64,
        name: &str,
        sha: char,
        conclusion: &str,
        attempt: u32,
    ) -> WorkflowRun {
        WorkflowRun {
            run_id: id,
            workflow_id: workflow,
            name: name.into(),
            event: "push".into(),
            head_sha: oid(sha),
            status: "completed".into(),
            conclusion: Some(conclusion.into()),
            attempt,
            created_at_ms: T - 50 * 60_000,
            started_at_ms: Some(T - 49 * 60_000),
            updated_at_ms: Some(T - 40 * 60_000),
        }
    }

    /// GitHub's rollup of each commit when Actions is its only CI
    /// (NEX-333): a cancelled run fails it, as on GitHub.
    fn actions_rollups(commits: &[LandedCommit], runs: &[WorkflowRun]) -> RollupsRead {
        let states = commits
            .iter()
            .map(|c| {
                let mine: Vec<&WorkflowRun> = runs.iter().filter(|r| r.head_sha == c.oid).collect();
                let newest = crate::landed::newest_runs(&mine);
                let failed = |r: &&WorkflowRun| {
                    matches!(
                        r.conclusion.as_deref(),
                        Some("failure" | "timed_out" | "startup_failure" | "cancelled")
                    )
                };
                let state = if newest.is_empty() {
                    None
                } else if newest.iter().any(failed) {
                    Some("FAILURE")
                } else if newest.iter().any(|r| r.status != "completed") {
                    Some("PENDING")
                } else {
                    Some("SUCCESS")
                };
                RollupRead {
                    oid: c.oid.clone(),
                    state: state.map(Into::into),
                    found: true,
                }
            })
            .collect();
        RollupsRead {
            states,
            checks: Vec::new(),
        }
    }

    fn landed(commits: Vec<LandedCommit>, events: &[u64], runs: Vec<WorkflowRun>) -> RepoLanded {
        RepoLanded {
            rollups: actions_rollups(&commits, &runs),
            repo_db_id: 1,
            branch: Some("main".into()),
            commits,
            events: events
                .iter()
                .map(|id| (format!("activity:{id}"), EventState::Done))
                .collect(),
            runs,
            push: None,
            queue: None,
            runs_full: false,
            chain: None,
            releases: None,
            frontier: crate::landed::Frontier::Keep,
            chain_below: None,
            sizes: Vec::new(),
            closes: Default::default(),
            run_facts: Default::default(),
        }
    }

    /// Repo 1 with PR #5 (head `a`, a commit `c`) and PR #43 (stored with
    /// its size), and these events.
    async fn setup(name: &str, events: Vec<EventRecord>) -> (Dir, Cache) {
        let dir = Dir::new(name);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let five = with_ci(pr(1, 5, "Five", 10), Some(CiState::Success), None);
        let mut stored = with_shape(
            with_ci(pr(1, 43, "Stored title", 10), Some(CiState::Success), None),
            Some(Some(SIZE)),
            None,
        );
        stored.details.as_mut().unwrap().head_sha = Some(oid('7'));
        cache
            .record_section_fetch(fetch("s", T - 1, true, vec![five, stored]))
            .await
            .unwrap();
        let mut d = detail(vec![], vec![]);
        d.pr = with_ci(pr(1, 5, "Five", 10), Some(CiState::Success), None);
        d.commits = Some(PrCommits {
            messages: vec![CommitMessage {
                oid: oid('c'),
                message: "Work".into(),
            }],
            total: 1,
        });
        cache.record_pr_detail(T - 1, d).await.unwrap();
        cache
            .record_repo_events(
                RepoEvents {
                    repo_db_id: 1,
                    events,
                    etag: None,
                    complete_since_ms: Some(T - 30 * 86_400_000),
                    not_modified: false,
                    older_cursor: None,
                },
                T,
                T,
            )
            .await
            .unwrap();
        (dir, cache)
    }

    #[tokio::test]
    async fn an_older_landed_read_grows_and_stays_bounded() {
        use crate::landed::{FEED_LIMIT, Filter, MAX_FEED_LIMIT};
        let (_dir, cache) = setup(
            "landed-older-budget",
            vec![ev(1, "pr_merge", "refs/heads/main", 'a')],
        )
        .await;
        let count = MAX_FEED_LIMIT + 1;
        let commits = (0..count)
            .map(|i| {
                let mut c = commit(1, 'a', i as u32, PrLink::None, None);
                c.oid = format!("{:040x}", i + 1);
                c
            })
            .collect();
        cache
            .record_landed(landed(commits, &[1], vec![]), T, T)
            .await
            .unwrap();
        let first = cache
            .landed_feed(Filter::default(), T - 86_400_000, T, vec![1], true)
            .await
            .unwrap();
        assert_eq!(first.rows.len(), FEED_LIMIT);
        let next = first.filter.older(first.total).unwrap();
        let more = cache
            .landed_feed(next.clone(), T - 86_400_000, T, vec![1], true)
            .await
            .unwrap();
        assert_eq!(more.rows.len(), next.limit);
        assert!(more.rows.starts_with(&first.rows));
        assert_eq!(more.total, first.total);
        let capped = cache
            .landed_feed(
                Filter {
                    limit: usize::MAX,
                    ..next
                },
                T - 86_400_000,
                T,
                vec![1],
                true,
            )
            .await
            .unwrap();
        assert_eq!(capped.rows.len(), MAX_FEED_LIMIT);
        assert_eq!(capped.total, count as u64);
    }

    /// NEX-290: a landing's runs as the feed counts them: the newest of
    /// each workflow, worst first, the older ones counted, and the same
    /// CI as the landing's row.
    #[tokio::test]
    async fn a_landings_runs_are_its_newest_worst_first() {
        use crate::landed::{Ci, Filter};
        let (_dir, cache) =
            setup("landing-runs", vec![ev(1, "push", "refs/heads/main", 'a')]).await;
        let runs = vec![
            run(1, 1, "Tests", 'a', "success", 1),
            run(2, 1, "Tests", 'a', "failure", 1),
            run(3, 2, "Build", 'a', "success", 1),
            run(4, 3, "Lint", 'a', "success", 1),
            // Another commit's run.
            run(5, 4, "Docs", 'b', "failure", 1),
        ];
        cache
            .record_landed(
                landed(vec![commit(1, 'a', 0, PrLink::None, None)], &[1], runs),
                T,
                T,
            )
            .await
            .unwrap();
        let got = cache
            .landing_runs("org/repo1".into(), oid('a'))
            .await
            .unwrap();
        let names: Vec<&str> = got.runs.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Tests", "Build", "Lint"]);
        assert_eq!(got.runs[0].run_id, 2, "the newest run of the workflow");
        assert_eq!(got.replaced, 1);
        let feed = cache
            .landed_feed(Filter::default(), T - 86_400_000, T, vec![1], false)
            .await
            .unwrap();
        assert_eq!(got.ci, Ci::Fail);
        assert_eq!(got.ci, feed.rows[0].ci);
        assert_eq!(got.landed_at_ms, Some(feed.rows[0].landed_at_ms));
        assert_eq!(got.headline, Some(feed.rows[0].headline.clone()));
    }

    fn failed_job(id: u64, conclusion: &str) -> crate::rerun::JobInfo {
        crate::rerun::JobInfo {
            id,
            name: format!("job {id}"),
            status: "completed".into(),
            conclusion: Some(conclusion.into()),
            started_at_ms: Some(T),
            completed_at_ms: Some(T + 60_000),
        }
    }

    /// NEX-304: the failed jobs of a run's stored attempt come with its
    /// landing, in the host's order. Not read is not "none failed", and
    /// neither is "no job ran". A failed sync leaves them; a new attempt
    /// takes them away, since they are another attempt's.
    #[tokio::test]
    async fn a_runs_failed_jobs_hold_for_their_attempt() {
        let (_dir, cache) = setup(
            "run-failed-jobs",
            vec![ev(1, "push", "refs/heads/main", 'a')],
        )
        .await;
        let commits = vec![commit(1, 'a', 0, PrLink::None, None)];
        let runs = vec![
            run(1, 1, "Tests", 'a', "failure", 1),
            run(2, 2, "Lint", 'a', "failure", 1),
            run(3, 3, "Docs", 'a', "failure", 1),
        ];
        cache
            .record_landed(landed(commits, &[1], runs), T, T)
            .await
            .unwrap();
        let read = || cache.landing_runs("org/repo1".into(), oid('a'));
        assert_eq!(read().await.unwrap().jobs, []);
        let store = |run: u64, attempt: u32, jobs: Vec<crate::rerun::JobInfo>| {
            cache.record_run_jobs("org/repo1".into(), run, attempt, Arc::new(jobs))
        };
        let (b, a) = (failed_job(12, "failure"), failed_job(11, "timed_out"));
        let all = vec![b.clone(), failed_job(13, "success"), a.clone()];
        assert!(store(1, 1, all.clone()).await.unwrap());
        assert!(store(2, 1, vec![]).await.unwrap());
        let got = read().await.unwrap();
        let tests = got.jobs_of(1).unwrap();
        assert_eq!((tests.total, &tests.failed), (3, &vec![b, a]));
        let lint = got.jobs_of(2).unwrap();
        assert_eq!((lint.total, lint.failed.len()), (0, 0));
        assert_eq!(got.jobs_of(3), None, "not read");
        // Another attempt's jobs, another repo's, and a run ngt does not
        // hold: nothing is stored.
        let before = got;
        assert!(!store(3, 2, all.clone()).await.unwrap());
        assert!(!store(9, 1, all.clone()).await.unwrap());
        let other = cache.record_run_jobs("org/repo2".into(), 3, 1, Arc::new(all.clone()));
        assert!(!other.await.unwrap());
        cache
            .record_landed_failure(1, T + 1, "HTTP 403".into())
            .await
            .unwrap();
        assert_eq!(read().await.unwrap().jobs, before.jobs);
        // The same attempt read again keeps them; the next one does not.
        let again = |attempt| {
            let mut r = run(1, 1, "Tests", 'a', "failure", attempt);
            r.updated_at_ms = Some(T + 90_000);
            landed(vec![], &[], vec![r])
        };
        cache.record_landed(again(1), T + 2, T + 2).await.unwrap();
        assert_eq!(read().await.unwrap().jobs, before.jobs);
        cache.record_landed(again(2), T + 3, T + 3).await.unwrap();
        let got = read().await.unwrap();
        assert_eq!(got.jobs_of(1), None, "another attempt's jobs");
        assert_eq!(got.jobs_of(2), before.jobs_of(2));
    }

    /// NEX-304: a push run that did not start has no job (microsoft/vscode
    /// 39774020435). That its jobs are read changes no count: its landing
    /// is still red, and the window's count says the same. A cancelled run
    /// with no job is still no run.
    #[tokio::test]
    async fn stored_jobs_of_a_run_that_did_not_start_keep_its_landing_red() {
        use crate::landed::{Ci, Filter};
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "run-jobs-startup",
            vec![ev(1, "push", main, 'a'), ev(2, "push", main, 'b')],
        )
        .await;
        let commits = vec![
            commit(1, 'a', 0, PrLink::None, None),
            commit(2, 'b', 0, PrLink::None, None),
        ];
        let runs = vec![
            run(1, 1, "Tests", 'a', "startup_failure", 1),
            run(2, 1, "Tests", 'b', "failure", 1),
        ];
        // GitHub's rollup is not read: the runs alone say that it failed.
        let mut stored = landed(commits, &[1, 2], runs);
        stored.rollups = Default::default();
        cache.record_landed(stored, T, T).await.unwrap();
        let feed = || cache.landed_feed(Filter::default(), T - 86_400_000, T, vec![1], true);
        let before = feed().await.unwrap();
        assert_eq!((before.failed, before.rows.len()), (2, 2));
        assert!(before.rows.iter().all(|r| r.ci == Ci::Fail));
        for id in [1, 2] {
            let none = Arc::new(vec![]);
            let stored = cache.record_run_jobs("org/repo1".into(), id, 1, none);
            assert!(stored.await.unwrap());
        }
        let after = feed().await.unwrap();
        assert_eq!(after.failed, before.failed);
        assert_eq!(after.rows, before.rows);
    }

    /// NEX-304: a list with a job that has not ended is not final, also
    /// when the run ended.
    #[tokio::test]
    async fn a_list_with_a_running_job_is_not_stored() {
        let (_dir, cache) = setup(
            "run-jobs-one-running",
            vec![ev(1, "push", "refs/heads/main", 'a')],
        )
        .await;
        let commits = vec![commit(1, 'a', 0, PrLink::None, None)];
        let runs = vec![run(1, 1, "Tests", 'a', "failure", 1)];
        cache
            .record_landed(landed(commits, &[1], runs), T, T)
            .await
            .unwrap();
        let held = |repo: &str, run| cache.run_attempt(repo.into(), run);
        assert_eq!(held("org/repo1", 1).await.unwrap(), Some((1, true)));
        assert_eq!(held("org/repo1", 9).await.unwrap(), None, "no such run");
        assert_eq!(held("org/repo2", 1).await.unwrap(), None, "another repo's");
        let mut running = failed_job(12, "failure");
        running.status = "in_progress".into();
        running.conclusion = None;
        let jobs = Arc::new(vec![failed_job(11, "failure"), running]);
        let stored = cache.record_run_jobs("org/repo1".into(), 1, 1, jobs);
        assert!(!stored.await.unwrap());
        let got = cache.landing_runs("org/repo1".into(), oid('a')).await;
        assert_eq!(got.unwrap().jobs, []);
    }

    /// NEX-304: the jobs of a run that still runs can change, so they are
    /// not stored, and the database refuses them too.
    #[tokio::test]
    async fn a_running_runs_jobs_are_not_stored() {
        let (_dir, cache) = setup(
            "run-jobs-running",
            vec![ev(1, "push", "refs/heads/main", 'a')],
        )
        .await;
        let mut running = run(1, 1, "Tests", 'a', "success", 1);
        running.status = "in_progress".into();
        running.conclusion = None;
        let commits = vec![commit(1, 'a', 0, PrLink::None, None)];
        let runs = vec![running, run(2, 2, "Lint", 'a', "failure", 1)];
        cache
            .record_landed(landed(commits, &[1], runs), T, T)
            .await
            .unwrap();
        let jobs = Arc::new(vec![failed_job(11, "failure")]);
        let stored = cache.record_run_jobs("org/repo1".into(), 1, 1, jobs);
        assert!(!stored.await.unwrap());
        let got = cache.landing_runs("org/repo1".into(), oid('a')).await;
        assert_eq!(got.unwrap().jobs, []);
        let conn = Connection::open(cache.path()).unwrap();
        for bad in [
            "UPDATE workflow_runs SET jobs = 1, failed_jobs = '[]' WHERE run_id = 1",
            "UPDATE workflow_runs SET jobs = NULL, failed_jobs = '[]' WHERE run_id = 2",
            "UPDATE workflow_runs SET jobs = 1, failed_jobs = '{}' WHERE run_id = 2",
            "UPDATE workflow_runs SET jobs = 1, failed_jobs = 'x' WHERE run_id = 2",
        ] {
            assert!(conn.execute_batch(bad).is_err(), "{bad}");
        }
    }

    /// Step 89 (NEX-304) upgrades a cache in place: the runs stay, and
    /// their jobs are not read.
    #[tokio::test]
    async fn step_89_upgrades_in_place() {
        let (dir, cache) = setup(
            "run-jobs-upgrade",
            vec![ev(1, "push", "refs/heads/main", 'a')],
        )
        .await;
        let commits = vec![commit(1, 'a', 0, PrLink::None, None)];
        let runs = vec![run(1, 1, "Tests", 'a', "failure", 1)];
        cache
            .record_landed(landed(commits, &[1], runs), T, T)
            .await
            .unwrap();
        let before = cache
            .landing_runs("org/repo1".into(), oid('a'))
            .await
            .unwrap();
        let path = cache.path().to_owned();
        drop(cache);
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(UNDO_89).unwrap();
        conn.execute_batch("PRAGMA user_version = 88;").unwrap();
        drop(conn);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let got = cache.landing_runs("org/repo1".into(), oid('a')).await;
        assert_eq!(got.unwrap(), before);
    }

    /// NEX-290: no stored run says what is known. A runs list that does
    /// not reach the landing: not read yet. One that reaches it: no runs.
    /// An old commit's "no runs" may be expired history, so it is not
    /// known. A commit the cache does not hold is not read yet.
    #[tokio::test]
    async fn a_landing_without_runs_says_what_is_known() {
        use crate::ci::DAY_MS;
        use crate::landed::{Ci, RunsRead};
        let (_dir, cache) = setup(
            "landing-no-runs",
            vec![ev(1, "push", "refs/heads/main", 'a')],
        )
        .await;
        let commits = vec![commit(1, 'a', 0, PrLink::None, None)];
        cache
            .record_landed(landed(commits, &[1], vec![]), T, T)
            .await
            .unwrap();
        let unread = cache
            .landing_runs("org/repo1".into(), oid('a'))
            .await
            .unwrap();
        assert_eq!((unread.ci, unread.ci_at(T)), (Ci::Unknown, Ci::Unknown));
        let read = |since: i64| RunsRead {
            etag: None,
            since_ms: Some(since),
        };
        let mut whole = landed(vec![], &[], vec![]);
        whole.push = Some(read(T - 400 * DAY_MS));
        whole.queue = Some(read(T - 400 * DAY_MS));
        cache.record_landed(whole, T, T).await.unwrap();
        let got = cache
            .landing_runs("org/repo1".into(), oid('a'))
            .await
            .unwrap();
        assert_eq!(got.ci, Ci::NoRuns);
        assert_eq!(got.synced_at_ms, Some(T));
        let at = got.landed_at_ms.unwrap();
        assert_eq!(got.ci_at(at + 1), Ci::NoRuns);
        assert_eq!(
            got.ci_at(at + 2 * DAY_MS),
            Ci::Unknown,
            "history may be gone"
        );
        let missing = cache
            .landing_runs("org/repo1".into(), oid('e'))
            .await
            .unwrap();
        assert_eq!((missing.ci, missing.landed_at_ms), (Ci::Unknown, None));
        assert!(missing.runs.is_empty());
    }

    #[tokio::test]
    async fn an_unlanded_commit_keeps_stored_facts_without_claiming_complete_ci() {
        use crate::landed::Ci;
        let (_dir, cache) = setup("unlanded-commit-facts", vec![]).await;
        cache
            .record_landed(
                landed(
                    vec![],
                    &[],
                    vec![
                        run(1, 1, "Tests", 'c', "success", 1),
                        run(2, 1, "Tests", 'c', "failure", 1),
                        run(3, 2, "Build", 'c', "success", 1),
                        run(4, 3, "Other commit", 'd', "failure", 1),
                    ],
                ),
                T,
                T,
            )
            .await
            .unwrap();
        let mut other_detail = detail(vec![], vec![]);
        other_detail.pr = with_ci(pr(2, 5, "Other repo", 10), Some(CiState::Success), None);
        other_detail.commits = Some(PrCommits {
            messages: vec![CommitMessage {
                oid: oid('c'),
                message: "Other repository headline".into(),
            }],
            total: 1,
        });
        cache.record_pr_detail(T - 1, other_detail).await.unwrap();
        let same_oid = cache
            .landing_runs("org/repo2".into(), oid('c'))
            .await
            .unwrap();
        assert_eq!(
            same_oid.headline.as_deref(),
            Some("Other repository headline")
        );
        assert!(same_oid.runs.is_empty(), "runs must not cross repositories");
        let got = cache
            .landing_runs("org/repo1".into(), oid('c'))
            .await
            .unwrap();
        assert_eq!(got.headline.as_deref(), Some("Work"));
        assert_eq!(
            got.runs.iter().map(|r| r.run_id).collect::<Vec<_>>(),
            [2, 3]
        );
        assert_eq!(got.replaced, 1);
        assert_eq!(got.ci, Ci::Unknown);
        assert_eq!(got.landed_at_ms, None);
        assert!(!got.complete);
        let other = cache
            .landing_runs("org/missing".into(), oid('c'))
            .await
            .unwrap();
        assert!(other.headline.is_none());
        assert!(other.runs.is_empty());
        assert_eq!(other.ci, Ci::Unknown);
        let missing = cache
            .landing_runs("org/repo1".into(), oid('e'))
            .await
            .unwrap();
        assert!(missing.headline.is_none());
        assert!(missing.runs.is_empty());
        assert_eq!(missing.ci, Ci::Unknown);
        assert!(!missing.complete);
    }

    /// NEX-290: a failed landed sync shows on the landing's runs and
    /// leaves them as stored; the next sync that ends well clears it.
    #[tokio::test]
    async fn a_failed_sync_shows_on_a_landing_until_one_ends_well() {
        let (_dir, cache) = setup(
            "landing-sync-failed",
            vec![ev(1, "push", "refs/heads/main", 'a')],
        )
        .await;
        let runs = vec![run(1, 1, "Tests", 'a', "failure", 1)];
        let commits = vec![commit(1, 'a', 0, PrLink::None, None)];
        cache
            .record_landed(landed(commits, &[1], runs), T, T)
            .await
            .unwrap();
        let read = || cache.landing_runs("org/repo1".into(), oid('a'));
        let before = read().await.unwrap();
        assert!(!before.sync_failed);
        cache
            .record_landed_failure(1, T + 1, "HTTP 403".into())
            .await
            .unwrap();
        let failed = read().await.unwrap();
        assert!(failed.sync_failed);
        assert_eq!(failed.runs, before.runs, "the rows stay");
        assert_eq!(failed.synced_at_ms, before.synced_at_ms, "the age stays");
        cache
            .record_landed(landed(vec![], &[], vec![]), T + 2, T + 2)
            .await
            .unwrap();
        assert!(!read().await.unwrap().sync_failed);
    }

    /// NEX-290: runs stored from a list that does not reach the landing
    /// are not all of them; a list that reaches it says so. A sync newer
    /// than the landing that left no run will not reach it later.
    #[tokio::test]
    async fn a_landing_knows_whether_its_list_reaches_it() {
        use crate::landed::RunsRead;
        let (_dir, cache) = setup(
            "landing-list-reach",
            vec![
                ev(1, "push", "refs/heads/main", 'a'),
                ev(2, "push", "refs/heads/main", 'c'),
            ],
        )
        .await;
        let runs = vec![run(1, 1, "Tests", 'a', "success", 1)];
        let commits = vec![
            commit(1, 'a', 0, PrLink::None, None),
            commit(1, 'b', 1, PrLink::None, None),
            commit(2, 'c', 0, PrLink::None, None),
        ];
        cache
            .record_landed(landed(commits, &[1, 2], runs), T, T)
            .await
            .unwrap();
        let read = |c: char| cache.landing_runs("org/repo1".into(), oid(c));
        let part = read('a').await.unwrap();
        assert!(!part.complete);
        assert!(!part.beyond_list(), "it has rows");
        // NEX-356: b came inside a's push and shows a's runs.
        assert_eq!(read('b').await.unwrap().runs, part.runs);
        let none = read('c').await.unwrap();
        assert!(!none.complete);
        assert!(none.beyond_list(), "the sync is newer than the landing");
        let whole = RunsRead {
            etag: None,
            since_ms: Some(0),
        };
        // The whole list holds the stored run: else it is an old copy.
        let mut l = landed(vec![], &[], vec![run(1, 1, "Tests", 'a', "success", 1)]);
        l.push = Some(whole.clone());
        l.queue = Some(whole);
        cache.record_landed(l, T + 1, T + 1).await.unwrap();
        assert!(read('a').await.unwrap().complete);
        assert!(!read('c').await.unwrap().beyond_list());
    }

    /// NEX-262: the window's facts beyond its rows. CI time by nearest
    /// rank over the commits whose CI finished with a time, equal to the
    /// rows' own times; the reverted count; and each branch's state now,
    /// by the `:ci` board's rule.
    #[tokio::test]
    async fn the_window_counts_reverts_ci_time_and_main_now() {
        use crate::landed::{Ci, FEED_LIMIT, Filter, MAX_FEED_LIMIT, Took};
        let (_dir, cache) = setup(
            "landed-window-facts",
            vec![ev(1, "pr_merge", "refs/heads/main", 'a')],
        )
        .await;
        let sha = |i: usize| format!("{:040x}", i + 1);
        // FEED_LIMIT + 14 commits: CI times past the loaded rows too.
        let count = FEED_LIMIT + 14;
        let commits: Vec<LandedCommit> = (0..count)
            .map(|i| {
                let mut c = commit(1, 'a', i as u32, PrLink::None, None);
                c.oid = sha(i);
                // The last commit reverts the one before it; the second
                // reverts a commit not stored, which counts for nothing.
                if i == count - 1 {
                    c.reverts = Some(sha(i - 1));
                }
                if i == 1 {
                    c.reverts = Some("f".repeat(40));
                }
                c
            })
            .collect();
        // Commits FEED_LIMIT .. +12 took 1 to 12 minutes; +12 runs still.
        let mut runs: Vec<WorkflowRun> = (0..12)
            .map(|k| {
                let mut r = run(100 + k as u64, 1, "CI", 'a', "success", 1);
                r.head_sha = sha(FEED_LIMIT + k);
                r.updated_at_ms = Some(r.created_at_ms + (k as i64 + 1) * 60_000);
                r
            })
            .collect();
        let mut running = run(200, 1, "CI", 'a', "success", 1);
        running.head_sha = sha(FEED_LIMIT + 12);
        running.status = "in_progress".into();
        running.conclusion = None;
        runs.push(running);
        // The newest landing (position 0) failed: main is red now.
        let mut red = run(300, 1, "CI", 'a', "failure", 1);
        red.head_sha = sha(0);
        runs.push(red);
        cache
            .record_landed(landed(commits, &[1], runs), T, T)
            .await
            .unwrap();
        let feed = cache
            .landed_feed(Filter::default(), T - 86_400_000, T, vec![1], true)
            .await
            .unwrap();
        assert_eq!(feed.rows.len(), FEED_LIMIT);
        assert_eq!(feed.facts.as_ref().unwrap().reverted, 1);
        // The alerts' read asks for the rows only (review of #316).
        let bare = cache
            .landed_feed(Filter::default(), T - 86_400_000, T, vec![1], false)
            .await
            .unwrap();
        assert_eq!((bare.facts, bare.rows), (None, feed.rows.clone()));
        let minutes = |m: i64| Some(m * 60_000);
        // 13 times: 1 to 12 minutes and the red one's 10. Nearest rank:
        // the 7th (7 minutes) and the 12th (11 minutes).
        assert_eq!(feed.facts.as_ref().unwrap().took.n, 13);
        let all = cache
            .landed_feed(
                Filter {
                    limit: MAX_FEED_LIMIT,
                    ..Filter::default()
                },
                T - 86_400_000,
                T,
                vec![1],
                true,
            )
            .await
            .unwrap();
        // A row inside a push shows its tip's time (NEX-335): the window
        // counts each run once, on its own commit.
        let by_rows = Took::of(
            all.rows
                .iter()
                .filter(|r| r.ci_on.is_none())
                .filter_map(|r| r.timing.took_ms)
                .collect(),
        );
        assert_eq!(
            feed.facts.as_ref().unwrap().took,
            by_rows,
            "the rows' own rule"
        );
        assert_eq!(feed.facts.as_ref().unwrap().took.median_ms, minutes(7));
        assert_eq!(feed.facts.as_ref().unwrap().took.p90_ms, minutes(11));
        // One red run, on the tip. The commits inside the push with no run
        // of their own show the tip's CI and name the tip (NEX-335).
        let red_rows: Vec<_> = all.rows.iter().filter(|r| r.ci == Ci::Fail).collect();
        assert_eq!(red_rows.iter().filter(|r| r.ci_on.is_none()).count(), 1);
        assert!(
            red_rows
                .iter()
                .all(|r| r.oid == sha(0) || r.ci_on.as_deref() == Some(sha(0).as_str()))
        );
        assert_eq!(feed.facts.as_ref().unwrap().main.repos, 1);
        assert_eq!(
            feed.facts.as_ref().unwrap().main.red.len(),
            1,
            "{:?}",
            feed.facts.as_ref().unwrap().main
        );
        assert_eq!(feed.facts.as_ref().unwrap().main.red[0].tip.oid, sha(0));
        assert_eq!(
            (
                feed.facts.as_ref().unwrap().main.green(),
                feed.facts.as_ref().unwrap().main.unknown
            ),
            (0, 0)
        );
    }

    /// Review of #472: this machine's clock runs 2 minutes behind
    /// GitHub's. The newest push is dated after the read of releases by
    /// GitHub, but ngt fetched it before that read: the count and the
    /// row's release stand. Both sides are ngt's clock (`fetched_at_ms`
    /// and `tags_success_ms`), never GitHub's against ngt's.
    #[tokio::test]
    async fn a_clock_behind_githubs_keeps_the_count() {
        use crate::landed::{
            ChainUpdate, Filter, Release, ReleasesRead, StoredTag, Tag, TagSource, Unreleased,
        };
        let main = "refs/heads/main";
        let mut new = ev(1, "push", main, 'b');
        new.occurred_at_ms = T + 2 * 60_000;
        let (_dir, cache) = setup(
            "landed-unreleased-clock",
            vec![new, ev(2, "push", main, 'a')],
        )
        .await;
        let mut first = landed(
            vec![
                commit(1, 'b', 0, PrLink::None, None),
                commit(2, 'a', 0, PrLink::None, None),
            ],
            &[1, 2],
            vec![],
        );
        first.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: vec![(oid('b'), 2), (oid('a'), 1)],
        });
        first.releases = Some(ReleasesRead::Read {
            source: TagSource::Releases,
            tags: vec![StoredTag {
                tag: Tag {
                    name: "v1.0.0".into(),
                    commit_oid: oid('a'),
                    at_ms: T - 60_000,
                    prerelease: false,
                },
                moving: false,
                base_seq: Some(1),
            }],
            complete_from_ms: 0,
        });
        // The events were fetched at T (`setup`), releases read at T.
        cache.record_landed(first, T, T).await.unwrap();
        let feed = cache
            .landed_feed(Filter::default(), T - 86_400_000, T, vec![1], true)
            .await
            .unwrap();
        let r = &feed.facts.as_ref().unwrap().releases[0];
        assert!(
            matches!(&r.unreleased, Unreleased::Known(w) if w.commits == 1),
            "{:?}",
            r.unreleased
        );
        assert_eq!(feed.rows[0].release, Release::NotYet);
    }

    /// Review of #472: nothing landed in 30 days, so ngt reads the repo's
    /// releases no more (`sync_repo` returns early). Events stay 90 days:
    /// a landing 31 days old must not keep the old count alive.
    #[tokio::test]
    async fn a_quiet_branch_has_no_count() {
        use crate::landed::{
            ChainUpdate, Filter, NotKnown, ReleasesRead, StoredTag, Tag, TagSource, Unreleased,
        };
        const DAY: i64 = 86_400_000;
        let mut old = ev(1, "push", "refs/heads/main", 'b');
        old.occurred_at_ms = T - 31 * DAY;
        let mut older = ev(2, "push", "refs/heads/main", 'a');
        older.occurred_at_ms = T - 32 * DAY;
        let (_dir, cache) = setup("landed-unreleased-quiet", vec![old, older]).await;
        let mut first = landed(
            vec![
                commit(1, 'b', 0, PrLink::None, None),
                commit(2, 'a', 0, PrLink::None, None),
            ],
            &[1, 2],
            vec![],
        );
        first.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: vec![(oid('b'), 2), (oid('a'), 1)],
        });
        first.releases = Some(ReleasesRead::Read {
            source: TagSource::Releases,
            tags: vec![StoredTag {
                tag: Tag {
                    name: "v1.0.0".into(),
                    commit_oid: oid('a'),
                    at_ms: T - 32 * DAY + 60_000,
                    prerelease: false,
                },
                moving: false,
                base_seq: Some(1),
            }],
            complete_from_ms: 0,
        });
        // The last read of releases, when `b` had just landed.
        cache
            .record_landed(first, T - 31 * DAY + 60_000, T - 31 * DAY + 60_000)
            .await
            .unwrap();
        let feed = cache
            .landed_feed(Filter::default(), T - DAY, T, vec![1], true)
            .await
            .unwrap();
        let r = &feed.facts.as_ref().unwrap().releases[0];
        assert_eq!(r.unreleased, Unreleased::Unknown(NotKnown::Quiet));
        assert_eq!(r.tip, None);
    }

    /// NEX-313: what waits to ship comes from the stored chain and list:
    /// the commits above the newest release, when the oldest of them
    /// landed, and how long after its landing each row's release came.
    /// A read of releases that fails after a new landing leaves the chain
    /// below the tip: the count is then not known, never the old one.
    #[tokio::test]
    async fn unreleased_counts_the_chain_above_the_newest_release() {
        use crate::landed::{
            ChainUpdate, Filter, NotKnown, Release, ReleasesRead, StoredTag, Tag, TagSource,
            Unreleased,
        };
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "landed-unreleased",
            vec![
                ev(10, "push", main, 'a'),
                ev(9, "push", main, 'b'),
                ev(8, "push", main, 'c'),
                ev(7, "push", main, 'd'),
            ],
        )
        .await;
        let min = 60_000;
        let release = |name: &str, at: char, ms: i64, base: Option<i64>| StoredTag {
            tag: Tag {
                name: name.into(),
                commit_oid: oid(at),
                at_ms: ms,
                prerelease: false,
            },
            moving: base.is_none(),
            base_seq: base,
        };
        let mut first = landed(
            vec![
                commit(10, 'a', 0, PrLink::None, None),
                commit(9, 'b', 0, PrLink::None, None),
                commit(8, 'c', 0, PrLink::None, None),
            ],
            &[10, 9, 8],
            vec![],
        );
        first.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: vec![(oid('c'), 3), (oid('b'), 2), (oid('a'), 1)],
        });
        first.releases = Some(ReleasesRead::Read {
            source: TagSource::Releases,
            tags: vec![
                // Published 30 s after `a` landed; `latest` moves.
                release("v1.0.0", 'a', T - 10 * min + 30_000, Some(1)),
                release("latest", 'c', T - min, None),
            ],
            complete_from_ms: 0,
        });
        cache.record_landed(first, T, T).await.unwrap();
        let read = || async {
            cache
                .landed_feed(Filter::default(), T - 86_400_000, T, vec![1], true)
                .await
                .unwrap()
        };
        let feed = read().await;
        let facts = feed.facts.as_ref().unwrap();
        assert_eq!(facts.releases.len(), 1);
        let r = &facts.releases[0];
        assert_eq!(
            (r.repo.as_str(), r.source, r.read_failed),
            ("org/repo1", Some(TagSource::Releases), false)
        );
        assert_eq!(
            r.placed
                .iter()
                .map(|t| t.tag.name.as_str())
                .collect::<Vec<_>>(),
            ["v1.0.0"]
        );
        let Unreleased::Known(w) = &r.unreleased else {
            panic!("{:?}", r.unreleased);
        };
        assert_eq!(
            (
                w.tag.as_str(),
                w.commits,
                w.oldest_landed_ms,
                w.released_at_ms,
                w.read_ms
            ),
            (
                "v1.0.0",
                2,
                Some(T - 9 * min),
                Some(T - 10 * min + 30_000),
                T
            )
        );
        let rows: Vec<(String, Option<i64>, Release, Option<i64>)> = feed
            .rows
            .iter()
            .map(|r| (r.oid.clone(), r.seq, r.release.clone(), r.released_after_ms))
            .collect();
        let v1 = Release::Tag {
            name: "v1.0.0".into(),
            prerelease: false,
        };
        assert_eq!(
            rows,
            [
                (oid('c'), Some(3), Release::NotYet, None),
                (oid('b'), Some(2), Release::NotYet, None),
                (oid('a'), Some(1), v1, Some(30_000)),
            ]
        );

        // `d` lands, and the read of releases fails: the chain stays
        // below it. The stored list stays, the count goes.
        let mut second = landed(vec![commit(7, 'd', 0, PrLink::None, None)], &[7], vec![]);
        second.releases = Some(ReleasesRead::Failed("boom".into()));
        cache.record_landed(second, T + 1, T + 1).await.unwrap();
        let feed = read().await;
        let r = &feed.facts.as_ref().unwrap().releases[0];
        assert!(r.read_failed);
        assert_eq!(r.unreleased, Unreleased::Unknown(NotKnown::Behind));
        assert_eq!(r.placed.len(), 1, "the stored list stays");
        assert_eq!(
            (feed.rows[0].seq, &feed.rows[0].release),
            (None, &Release::Unknown)
        );
    }

    /// #613: the landed sync's read of a merged PR's closing links makes
    /// a release head's list of fixed issues whole, and gives the
    /// landing's `closes #n`. The PRs whose links are due come released
    /// first; a read counts only for the PR's last update (a later update
    /// of the stored PR row makes it due again, and no longer counts); an
    /// older read never replaces a newer one; a PR that closes more issues
    /// than read is not whole. The rows leave with their landings.
    #[tokio::test]
    async fn a_landed_prs_closing_links_name_a_releases_fixes() {
        use crate::landed::{
            ChainUpdate, Filter, PrCloses, ReleasesRead, StoredTag, Tag, TagSource,
        };
        let main = "refs/heads/main";
        let (dir, cache) = setup(
            "landed-pr-closes",
            vec![
                ev(10, "push", main, 'a'),
                ev(9, "push", main, 'b'),
                ev(8, "push", main, 'c'),
                ev(7, "push", main, 'd'),
            ],
        )
        .await;
        let tag = |name: &str, at: char, ms: i64, base: i64| StoredTag {
            tag: Tag {
                name: name.into(),
                commit_oid: oid(at),
                at_ms: ms,
                prerelease: false,
            },
            moving: false,
            base_seq: Some(base),
        };
        // a (#5, a stored PR row updated at 10), b (#6) and c (#7); d is a
        // push. v0.9.0 holds a, v1.0.0 holds b: its own commit.
        let mut read = landed(
            vec![
                commit(10, 'a', 0, PrLink::Pr(5), Some("Five")),
                commit(9, 'b', 0, PrLink::Pr(6), Some("Six")),
                commit(8, 'c', 0, PrLink::Pr(7), Some("Seven")),
                commit(7, 'd', 0, PrLink::None, None),
            ],
            &[10, 9, 8, 7],
            vec![],
        );
        read.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: vec![(oid('d'), 4), (oid('c'), 3), (oid('b'), 2), (oid('a'), 1)],
        });
        read.releases = Some(ReleasesRead::Read {
            source: TagSource::Releases,
            tags: vec![
                tag("v0.9.0", 'a', T - 570_000, 1),
                tag("v1.0.0", 'b', T - 60_000, 2),
            ],
            complete_from_ms: 0,
        });
        cache.record_landed(read, T, T).await.unwrap();
        let due = || async {
            cache
                .landed_work(1, T - 86_400_000, T)
                .await
                .unwrap()
                .closes_due
        };
        assert_eq!(due().await, [(6, true), (5, true), (7, false)]);
        let v1 = || async {
            let feed = cache
                .landed_feed(Filter::default(), T - 86_400_000, T, vec![1], true)
                .await
                .unwrap();
            let closes: Vec<(String, Vec<(String, u64)>)> = feed
                .rows
                .iter()
                .map(|r| (r.oid.clone(), r.closes.clone()))
                .collect();
            (feed.facts.unwrap().releases[0].fixed[1].clone(), closes)
        };
        let (fixed, _) = v1().await;
        assert_eq!(
            fixed,
            Some(crate::landed::ReleaseFixes {
                issues: Vec::new(),
                whole: false,
            }),
            "not read: not known"
        );
        let closes = |number: u64, updated_ms: i64, issues: &[u64], more: bool| PrCloses {
            number,
            updated_ms,
            issues: issues
                .iter()
                .map(|n| ("org/repo1".to_owned(), *n))
                .collect(),
            more,
        };
        let store = |reads: Vec<PrCloses>, started: i64| {
            let mut l = landed(vec![], &[], vec![]);
            l.closes.reads = reads;
            let cache = cache.clone();
            async move { cache.record_landed(l, started, started).await.unwrap() }
        };
        let wrote = store(
            vec![closes(6, 20, &[30], false), closes(7, 20, &[], false)],
            T + 10,
        )
        .await;
        assert!(wrote > 0, "a new answer counts as written");
        let (fixed, rows) = v1().await;
        assert_eq!(
            fixed,
            Some(crate::landed::ReleaseFixes {
                issues: vec![("org/repo1".to_owned(), 30)],
                whole: true,
            })
        );
        assert_eq!(rows[2], (oid('b'), vec![("org/repo1".to_owned(), 30)]));
        assert_eq!(due().await, [(5, true)]);
        assert_eq!(
            store(vec![closes(6, 20, &[30], false)], T + 11).await,
            0,
            "the same answer again is no change"
        );
        store(vec![closes(6, 20, &[31], false)], T + 5).await;
        assert_eq!(
            v1().await.0.unwrap().issues,
            [("org/repo1".to_owned(), 30)],
            "an older read"
        );
        store(vec![closes(6, 20, &[30], true)], T + 12).await;
        assert!(!v1().await.0.unwrap().whole, "more issues than read");
        // PR #5's stored row is at update 10: a read for update 5 is
        // older, and stays due; a read for update 10 is its own.
        store(vec![closes(5, 5, &[40], false)], T + 13).await;
        assert_eq!(due().await, [(5, true)]);
        assert_eq!(v1().await.1[3], (oid('a'), Vec::new()));
        store(vec![closes(5, 10, &[40], false)], T + 14).await;
        assert!(due().await.is_empty());
        assert_eq!(
            v1().await.1[3],
            (oid('a'), vec![("org/repo1".to_owned(), 40)])
        );
        // The schema refuses other shapes.
        for sql in [
            "UPDATE landed_pr_closes SET issues_json = 'not json'",
            "UPDATE landed_pr_closes SET issues_json = '{}'",
            "UPDATE landed_pr_closes SET more = 2",
            "UPDATE landed_pr_closes SET pr_number = 0",
        ] {
            let sql = sql.to_owned();
            let refused = cache
                .call(move |c| c.execute(&sql, []).map_err(|e| Error::cache("write", e)))
                .await;
            assert!(refused.is_err(), "accepted");
        }
        // The landings leave after the retention, and their links too.
        let quiet = crate::events::RepoEvents {
            repo_db_id: 1,
            events: vec![],
            etag: None,
            complete_since_ms: None,
            not_modified: true,
            older_cursor: None,
        };
        let later = T + 91 * 86_400_000;
        cache.record_repo_events(quiet, later, later).await.unwrap();
        let left: i64 = cache
            .call(|c| {
                c.query_row("SELECT count(*) FROM landed_pr_closes", [], |r| r.get(0))
                    .map_err(|e| Error::cache("read", e))
            })
            .await
            .unwrap();
        assert_eq!(left, 0);
        drop(dir);
    }

    /// Re-check of #661: links stored while a PR was open are not the
    /// merged PR's. A state read alone does not move `updated_at_ms`, so
    /// only `state_fetched` tells, and the landed sync reads the links.
    #[tokio::test]
    async fn links_stored_before_a_state_read_are_read_again() {
        use crate::links::Links;
        use crate::provider::IssueLinks;
        let main = "refs/heads/main";
        let (_dir, cache) = setup("landed-pr-closes-left", vec![ev(10, "push", main, 'a')]).await;
        let links = IssueLinks {
            node_id: pr(1, 5, "", 0).node_id,
            links: Links {
                issues: vec![],
                more_issues: false,
            },
        };
        cache.record_links(T, vec![(links, 10)]).await.unwrap();
        let read = landed(
            vec![commit(10, 'a', 0, PrLink::Pr(5), Some("Five"))],
            &[10],
            vec![],
        );
        cache.record_landed(read, T, T).await.unwrap();
        let due = || async {
            let work = cache.landed_work(1, T - 86_400_000, T).await.unwrap();
            work.closes_due
        };
        assert!(due().await.is_empty(), "the stored links are the PR's");
        let node = pr(1, 5, "", 0).node_id;
        cache
            .record_left_states(vec![], vec![(node, PrState::Merged)], T + 1)
            .await
            .unwrap();
        assert_eq!(due().await, [(5, false)]);
    }

    /// Review of #613: a PR GitHub has no merged PR for (gone, or not
    /// merged) gets a row that leaves the due list and keeps its release
    /// head not known, never "none". A PR whose read failed for a reason
    /// the same query meets again waits 1 hour, then 6, then is not read
    /// again; a later read of it ends its strikes. The schema refuses rows
    /// of other shapes.
    #[tokio::test]
    async fn unreadable_and_failed_closing_links_leave_the_due_list() {
        use crate::landed::{
            ChainUpdate, ClosesRead, Filter, PrCloses, ReleasesRead, StoredTag, Tag, TagSource,
        };
        let main = "refs/heads/main";
        let (dir, cache) = setup(
            "landed-pr-closes-unreadable",
            vec![
                ev(10, "push", main, 'a'),
                ev(9, "push", main, 'b'),
                ev(8, "push", main, 'c'),
            ],
        )
        .await;
        let tag = |name: &str, at: char, ms: i64, base: i64| StoredTag {
            tag: Tag {
                name: name.into(),
                commit_oid: oid(at),
                at_ms: ms,
                prerelease: false,
            },
            moving: false,
            base_seq: Some(base),
        };
        let mut read = landed(
            vec![
                commit(10, 'a', 0, PrLink::Pr(5), Some("Five")),
                commit(9, 'b', 0, PrLink::Pr(6), Some("Six")),
                commit(8, 'c', 0, PrLink::Pr(7), Some("Seven")),
            ],
            &[10, 9, 8],
            vec![],
        );
        read.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: vec![(oid('c'), 3), (oid('b'), 2), (oid('a'), 1)],
        });
        read.releases = Some(ReleasesRead::Read {
            source: TagSource::Releases,
            tags: vec![
                tag("v0.9.0", 'a', T - 570_000, 1),
                tag("v1.0.0", 'b', T - 60_000, 2),
            ],
            complete_from_ms: 0,
        });
        cache.record_landed(read, T, T).await.unwrap();
        let due = |now: i64| {
            let cache = cache.clone();
            async move {
                cache
                    .landed_work(1, T - 86_400_000, now)
                    .await
                    .unwrap()
                    .closes_due
                    .into_iter()
                    .map(|(n, _)| n)
                    .collect::<Vec<u64>>()
            }
        };
        let store = |read: ClosesRead, started: i64| {
            let mut l = landed(vec![], &[], vec![]);
            l.closes = read;
            let cache = cache.clone();
            async move { cache.record_landed(l, started, started).await.unwrap() }
        };
        assert_eq!(due(T).await, [6, 5, 7]);
        // #6 is gone, #7 not merged.
        store(
            ClosesRead {
                unreadable: vec![(6, None), (7, Some(30))],
                ..ClosesRead::default()
            },
            T + 1,
        )
        .await;
        assert_eq!(due(T).await, [5]);
        let feed = cache
            .landed_feed(Filter::default(), T - 86_400_000, T, vec![1], true)
            .await
            .unwrap();
        assert_eq!(
            feed.facts.unwrap().releases[0].fixed[1],
            Some(crate::landed::ReleaseFixes {
                issues: Vec::new(),
                whole: false,
            }),
            "not known, never none"
        );
        // #5 fails: 1 hour, then 6, then never.
        let hour = 3_600_000;
        let strike = |at: i64| {
            store(
                ClosesRead {
                    failed: vec![5],
                    ..ClosesRead::default()
                },
                at,
            )
        };
        strike(T).await;
        assert!(due(T + hour - 1).await.is_empty());
        assert_eq!(due(T + hour).await, [5]);
        strike(T + hour).await;
        assert!(due(T + 7 * hour - 1).await.is_empty());
        assert_eq!(due(T + 7 * hour).await, [5]);
        strike(T + 7 * hour).await;
        assert!(due(T + 1_000 * hour).await.is_empty(), "never again");
        // A read of #5 ends its strikes.
        store(
            ClosesRead {
                reads: vec![PrCloses {
                    number: 5,
                    updated_ms: 10,
                    issues: Vec::new(),
                    more: false,
                }],
                ..ClosesRead::default()
            },
            T + 8 * hour,
        )
        .await;
        let strikes: i64 = cache
            .call(|c| {
                c.query_row("SELECT count(*) FROM landed_pr_closes_failed", [], |r| {
                    r.get(0)
                })
                .map_err(|e| Error::cache("read", e))
            })
            .await
            .unwrap();
        assert_eq!(strikes, 0);
        // The schema refuses other shapes.
        for sql in [
            "UPDATE landed_pr_closes SET updated_ms = 0 WHERE pr_number = 5",
            "UPDATE landed_pr_closes SET read_ms = 0 WHERE pr_number = 5",
            "UPDATE landed_pr_closes SET updated_ms = NULL WHERE pr_number = 5",
            "UPDATE landed_pr_closes SET updated_ms = 5 WHERE pr_number = 6",
            "UPDATE landed_pr_closes SET kind = 'other' WHERE pr_number = 5",
            "UPDATE landed_pr_closes SET more = 1 WHERE pr_number = 7",
            r#"UPDATE landed_pr_closes SET issues_json = '[["o/r", 1]]' WHERE pr_number = 7"#,
            r#"UPDATE landed_pr_closes SET issues_json = '[["o/r", 0]]' WHERE pr_number = 5"#,
            r#"UPDATE landed_pr_closes SET issues_json = '[[1, 2]]' WHERE pr_number = 5"#,
            r#"UPDATE landed_pr_closes SET issues_json = '[["o/r"]]' WHERE pr_number = 5"#,
            "INSERT INTO landed_pr_closes_failed VALUES (1, 9, 0, 1)",
            "INSERT INTO landed_pr_closes_failed VALUES (1, 9, 1, 0)",
        ] {
            let sql = sql.to_owned();
            let refused = cache
                .call(move |c| c.execute(&sql, []).map_err(|e| Error::cache("write", e)))
                .await;
            assert!(refused.is_err(), "accepted");
        }
        drop(dir);
    }

    /// NEX-422: an issue's ship tag comes from Landed's stored releases
    /// of its fix's merge commit: `in v1.0.0` for a commit the release
    /// holds, `not released` for one on the chain above it, not known for
    /// a commit Landed never placed. Landed's rows say which issues their
    /// PR closes, and each tab counts its members per repo.
    #[tokio::test]
    async fn an_issue_ships_in_the_release_that_holds_its_fix() {
        use crate::issues::{Ship, ShipUnknown};
        use crate::landed::{ChainUpdate, Filter, ReleasesRead, StoredTag, Tag, TagSource};
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "landed-issue-ship",
            vec![
                ev(10, "push", main, 'a'),
                ev(9, "push", main, 'b'),
                ev(8, "push", main, 'c'),
                ev(7, "push", main, 'd'),
            ],
        )
        .await;
        // `d` reverts `c` (review of NEX-422: a reverted fix never ships).
        let revert = LandedCommit {
            reverts: Some(oid('c')),
            ..commit(7, 'd', 0, PrLink::None, None)
        };
        let mut read = landed(
            vec![
                commit(10, 'a', 0, PrLink::Pr(5), Some("Five")),
                commit(9, 'b', 0, PrLink::None, None),
                commit(8, 'c', 0, PrLink::None, None),
                revert,
            ],
            &[10, 9, 8, 7],
            vec![],
        );
        read.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: vec![(oid('d'), 4), (oid('c'), 3), (oid('b'), 2), (oid('a'), 1)],
        });
        read.releases = Some(ReleasesRead::Read {
            source: TagSource::Releases,
            tags: vec![StoredTag {
                tag: Tag {
                    name: "v1.0.0".into(),
                    commit_oid: oid('a'),
                    at_ms: T - 60_000,
                    prerelease: false,
                },
                moving: false,
                base_seq: Some(1),
            }],
            complete_from_ms: 0,
        });
        cache.record_landed(read, T, T).await.unwrap();
        // Issue 20's fix (PR #5) merged as `a`; 21's as `b`; 22's as a
        // commit Landed never placed; 23's as `c`, which `d` reverts. 24
        // is open, and its fix merged as `a`.
        let fixed = |number: u64, pr: u64, merge: char| {
            let mut i = super::issues::issue(1, number, T - 5_000);
            let f = i.fixes.as_mut().unwrap();
            f.total = 1;
            f.prs[0].number = pr;
            f.prs[0].node_id = format!("PR_{pr}");
            f.prs[0].merge_oid = Some(oid(merge));
            f.prs[0].merged_at_ms = Some(T - 20 * 60_000);
            i
        };
        let fetch = super::issues::tab(
            "is:issue mine",
            T,
            true,
            vec![
                fixed(20, 5, 'a'),
                fixed(21, 6, 'b'),
                fixed(22, 7, 'e'),
                fixed(23, 8, 'c'),
                crate::issues::IssueRecord {
                    state: ngt_proto::IssueState::Open,
                    state_reason: None,
                    closed_at_ms: None,
                    closer: None,
                    ..fixed(24, 9, 'a')
                },
            ],
        );
        cache.record_issue_tab(fetch).await.unwrap();
        let rows = cache.issue_rows("is:issue mine".into(), 10).await.unwrap();
        let mut ships: Vec<(u64, Ship)> = rows
            .issues
            .iter()
            .map(|i| (i.record.number, i.ship.clone()))
            .collect();
        ships.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
        assert_eq!(
            ships,
            [
                (24, Ship::MergedOpen),
                (23, Ship::Reverted),
                (22, Ship::Unknown(ShipUnknown::NotPlaced)),
                (21, Ship::NotReleased),
                (
                    20,
                    Ship::In {
                        release: "v1.0.0".into(),
                        prerelease: false
                    }
                ),
            ]
        );
        assert!(
            rows.issues.iter().all(|i| i.record.body.is_none()),
            "a list reads no body"
        );
        let feed = cache
            .landed_feed(Filter::default(), T - 86_400_000, T, vec![1], false)
            .await
            .unwrap();
        let closes: Vec<(String, Vec<(String, u64)>)> = feed
            .rows
            .iter()
            .map(|r| (r.oid.clone(), r.closes.clone()))
            .collect();
        assert_eq!(
            closes,
            [
                (oid('d'), Vec::new()),
                (oid('c'), Vec::new()),
                (oid('b'), Vec::new()),
                (oid('a'), vec![("org/repo1".to_owned(), 20)]),
            ]
        );
        // NEX-426: the release's own commit `a` names the issue its PR
        // closes. No release below bounds v1.0.0, and PR #5's own closing
        // links were never read: the list is not whole.
        let feed = cache
            .landed_feed(Filter::default(), T - 86_400_000, T, vec![1], true)
            .await
            .unwrap();
        let releases = &feed.facts.as_ref().unwrap().releases;
        assert_eq!(
            releases[0].fixed,
            [Some(crate::landed::ReleaseFixes {
                issues: vec![("org/repo1".to_owned(), 20)],
                whole: false,
            })]
        );
        // Review of NEX-426: a window with no landing at or above the
        // release's base shows no head for it, so its links are not read.
        let feed = cache
            .landed_feed(Filter::default(), T, T, vec![1], true)
            .await
            .unwrap();
        assert_eq!(feed.facts.as_ref().unwrap().releases[0].fixed, [None]);
        let sizes = cache
            .issue_tab_sizes(vec!["is:issue mine".into(), "is:issue other".into()])
            .await
            .unwrap();
        assert_eq!(sizes[0].repos, [("org/repo1".to_owned(), 5)]);
        assert!(sizes[0].sync.as_ref().unwrap().last_synced_at_ms.is_some());
        assert_eq!((sizes[1].rows(), sizes[1].sync.clone()), (0, None));
        // The PR view's Fixes line: the issues whose closing PRs name the
        // PR, with the issue as stored.
        let five = ngt_proto::PrId {
            host: Host::github_com(),
            repo_db_id: 1,
            number: 5,
        };
        let closed = cache.issues_closed_by(five.clone(), None).await.unwrap();
        let named = |closed: &[crate::cache::ClosedIssue]| {
            closed
                .iter()
                .map(|c| (c.repo.clone(), c.number, c.issue.is_some()))
                .collect::<Vec<_>>()
        };
        assert_eq!(named(&closed), [("org/repo1".to_owned(), 20, true)]);
        // The PR's own links for its last update are the whole answer: the
        // tab's read of #20 can be from before the PR's body changed
        // (review of NEX-422). Links that hold fewer than GitHub's add the
        // tabs' reads.
        let links = |more_issues: bool| crate::links::Links {
            issues: vec![crate::links::Issue {
                repo: "org/repo1".into(),
                number: 21,
                prs: Vec::new(),
                more: false,
            }],
            more_issues,
        };
        let closed = cache
            .issues_closed_by(five.clone(), Some(links(false)))
            .await
            .unwrap();
        assert_eq!(named(&closed), [("org/repo1".to_owned(), 21, true)]);
        let closed = cache
            .issues_closed_by(five, Some(links(true)))
            .await
            .unwrap();
        assert_eq!(
            named(&closed),
            [
                ("org/repo1".to_owned(), 21, true),
                ("org/repo1".to_owned(), 20, true)
            ]
        );
    }

    /// The issue tab `is:issue mine` of repo 1, read at `T`: each issue
    /// closed as done, its fixes merged as the given commits, in order.
    async fn ships_of(
        cache: &Cache,
        issues: Vec<(u64, Vec<(u64, char)>)>,
    ) -> Vec<(u64, crate::issues::Ship, Option<usize>)> {
        let records = issues
            .into_iter()
            .map(|(number, merges)| {
                let mut i = super::issues::issue(1, number, T - 5_000);
                let f = i.fixes.as_mut().unwrap();
                let one = f.prs[0].clone();
                f.prs = merges
                    .iter()
                    .enumerate()
                    .map(|(n, (pr, merge))| crate::issues::FixPr {
                        number: *pr,
                        node_id: format!("PR_{pr}"),
                        merge_oid: Some(oid(*merge)),
                        merged_at_ms: Some(T - (30 - n as i64) * 60_000),
                        ..one.clone()
                    })
                    .collect();
                f.total = f.prs.len() as u64;
                i
            })
            .collect();
        let fetch = super::issues::tab("is:issue mine", T, true, records);
        cache.record_issue_tab(fetch).await.unwrap();
        let rows = cache.issue_rows("is:issue mine".into(), 10).await.unwrap();
        let mut ships: Vec<_> = rows
            .issues
            .iter()
            .map(|i| (i.record.number, i.ship.clone(), i.ship_at))
            .collect();
        ships.sort_by_key(|(n, ..)| *n);
        ships
    }

    /// Second review of NEX-422: a fix reverted and then landed again
    /// ships in the release of the merge that stayed, and a revert that
    /// was reverted itself is not known; a fix whose every merge was
    /// reverted stays `reverted`.
    #[tokio::test]
    async fn a_fix_landed_again_after_its_revert_ships() {
        use crate::issues::{Ship, ShipUnknown};
        use crate::landed::{ChainUpdate, ReleasesRead, StoredTag, Tag, TagSource};
        let main = "refs/heads/main";
        let ids = [20, 19, 18, 17, 16, 15];
        let chars = ['a', 'b', 'c', 'd', 'e', 'f'];
        let (_dir, cache) = setup(
            "landed-issue-relanded",
            ids.iter()
                .zip(chars)
                .map(|(id, c)| ev(*id, "push", main, c))
                .collect(),
        )
        .await;
        // `a` merges PR #5; `b` reverts it; `c` merges PR #6, the fix
        // again. `d` merges PR #7; `e` reverts it; `f` reverts `e`.
        let reverts = |id: u64, c: char, of: char| LandedCommit {
            reverts: Some(oid(of)),
            ..commit(id, c, 0, PrLink::None, None)
        };
        let mut read = landed(
            vec![
                commit(20, 'a', 0, PrLink::Pr(5), Some("Five")),
                reverts(19, 'b', 'a'),
                commit(18, 'c', 0, PrLink::None, None),
                commit(17, 'd', 0, PrLink::None, None),
                reverts(16, 'e', 'd'),
                reverts(15, 'f', 'e'),
            ],
            &ids,
            vec![],
        );
        read.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: chars
                .iter()
                .rev()
                .zip((1..=6).rev())
                .map(|(c, n)| (oid(*c), n))
                .collect(),
        });
        read.releases = Some(ReleasesRead::Read {
            source: TagSource::Releases,
            tags: vec![StoredTag {
                tag: Tag {
                    name: "v1.0.0".into(),
                    commit_oid: oid('f'),
                    at_ms: T - 60_000,
                    prerelease: false,
                },
                moving: false,
                base_seq: Some(6),
            }],
            complete_from_ms: 0,
        });
        cache.record_landed(read, T, T).await.unwrap();
        let ships = ships_of(
            &cache,
            vec![
                (30, vec![(5, 'a'), (6, 'c')]),
                (31, vec![(7, 'd')]),
                (32, vec![(5, 'a')]),
            ],
        )
        .await;
        assert_eq!(
            ships,
            [
                (
                    30,
                    Ship::In {
                        release: "v1.0.0".into(),
                        prerelease: false
                    },
                    Some(1)
                ),
                (31, Ship::Unknown(ShipUnknown::RevertReverted), Some(0)),
                (32, Ship::Reverted, Some(0)),
            ]
        );
    }

    /// NEX-422 follow-up (L-B): a revert is `reverted` only when every
    /// commit after the revert on the stored chain has a landing whose
    /// revert link was read: one Landed did not read could revert the
    /// revert. Else not known, and the next merged PR does not decide as
    /// if the first were cleanly reverted.
    #[tokio::test]
    async fn a_revert_with_an_unread_commit_after_it_is_not_known() {
        use crate::issues::{Ship, ShipUnknown};
        use crate::landed::{ChainUpdate, ReleasesRead, StoredTag, Tag, TagSource};
        let main = "refs/heads/main";
        let ids = [20, 19, 17, 16, 15];
        let landings = ['a', 'b', 'd', 'e', 'f'];
        let (_dir, cache) = setup(
            "landed-issue-revert-gap",
            ids.iter()
                .zip(landings)
                .map(|(id, c)| ev(*id, "push", main, c))
                .collect(),
        )
        .await;
        // `a` merges PR #5 and `b` reverts it; the chain holds `c` (3)
        // with no landing. `d` merges PR #7 and `e` reverts it; `f`
        // merges PR #6 and is in v1.0.0.
        let reverts = |id: u64, c: char, of: char| LandedCommit {
            reverts: Some(oid(of)),
            ..commit(id, c, 0, PrLink::None, None)
        };
        let mut read = landed(
            vec![
                commit(20, 'a', 0, PrLink::Pr(5), Some("Five")),
                reverts(19, 'b', 'a'),
                commit(17, 'd', 0, PrLink::None, None),
                reverts(16, 'e', 'd'),
                commit(15, 'f', 0, PrLink::None, None),
            ],
            &ids,
            vec![],
        );
        read.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: ['f', 'e', 'd', 'c', 'b', 'a']
                .iter()
                .zip((1..=6).rev())
                .map(|(c, n)| (oid(*c), n))
                .collect(),
        });
        read.releases = Some(ReleasesRead::Read {
            source: TagSource::Releases,
            tags: vec![StoredTag {
                tag: Tag {
                    name: "v1.0.0".into(),
                    commit_oid: oid('f'),
                    at_ms: T - 60_000,
                    prerelease: false,
                },
                moving: false,
                base_seq: Some(6),
            }],
            complete_from_ms: 0,
        });
        cache.record_landed(read, T, T).await.unwrap();
        let ships = ships_of(
            &cache,
            vec![
                (50, vec![(5, 'a')]),
                (51, vec![(5, 'a'), (6, 'f')]),
                (52, vec![(7, 'd')]),
                (53, vec![(7, 'd'), (6, 'f')]),
            ],
        )
        .await;
        let in_v1 = Ship::In {
            release: "v1.0.0".into(),
            prerelease: false,
        };
        let not_known = Ship::Unknown(ShipUnknown::RevertUndoneNotKnown);
        assert_eq!(
            ships,
            [
                (50, not_known.clone(), Some(0)),
                (51, not_known, Some(0)),
                // Every commit after `e` was read: a clean revert.
                (52, Ship::Reverted, Some(0)),
                (53, in_v1, Some(1)),
            ]
        );
        // A landing whose revert link was not read (a row from before
        // NEX-69) could revert any revert of the repo.
        rusqlite::Connection::open(cache.path())
            .unwrap()
            .execute(
                "UPDATE landed_commits SET reverts_known = 0 WHERE oid = ?1",
                [oid('a')],
            )
            .unwrap();
        let rows = cache.issue_rows("is:issue mine".into(), 10).await.unwrap();
        let ship = |n: u64| {
            let i = rows.issues.iter().find(|i| i.record.number == n).unwrap();
            i.ship.clone()
        };
        assert_eq!(ship(52), Ship::Unknown(ShipUnknown::RevertUndoneNotKnown));
    }

    /// Second review of NEX-422: a release claimed for a fix holds only
    /// when every commit after its merge on the stored chain, up to the
    /// release's base (or the tip, for "not released"), has a landing
    /// whose revert link was read. A commit Landed did not read could
    /// revert the fix.
    #[tokio::test]
    async fn a_commit_landed_did_not_read_leaves_the_ship_unknown() {
        use crate::issues::{Ship, ShipUnknown};
        use crate::landed::{ChainUpdate, ReleasesRead, StoredTag, Tag, TagSource};
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "landed-issue-gap",
            vec![
                ev(20, "push", main, 'a'),
                ev(18, "push", main, 'c'),
                ev(16, "push", main, 'e'),
            ],
        )
        .await;
        // The chain holds `b` (2) and `f` (6) with no landing.
        let mut read = landed(
            vec![
                commit(20, 'a', 0, PrLink::None, None),
                commit(18, 'c', 0, PrLink::None, None),
                commit(16, 'e', 0, PrLink::None, None),
            ],
            &[20, 18, 16],
            vec![],
        );
        read.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: ['f', 'e', 'd', 'c', 'b', 'a']
                .iter()
                .zip((1..=6).rev())
                .map(|(c, n)| (oid(*c), n))
                .collect(),
        });
        read.releases = Some(ReleasesRead::Read {
            source: TagSource::Releases,
            tags: vec![StoredTag {
                tag: Tag {
                    name: "v1.0.0".into(),
                    commit_oid: oid('c'),
                    at_ms: T - 60_000,
                    prerelease: false,
                },
                moving: false,
                base_seq: Some(3),
            }],
            complete_from_ms: 0,
        });
        cache.record_landed(read, T, T).await.unwrap();
        let ships = ships_of(
            &cache,
            vec![
                (40, vec![(5, 'a')]),
                (41, vec![(6, 'c')]),
                (42, vec![(7, 'e')]),
            ],
        )
        .await;
        let ships: Vec<(u64, Ship)> = ships.into_iter().map(|(n, s, _)| (n, s)).collect();
        assert_eq!(
            ships,
            [
                (40, Ship::Unknown(ShipUnknown::RevertNotKnown)),
                (
                    41,
                    Ship::In {
                        release: "v1.0.0".into(),
                        prerelease: false
                    }
                ),
                (42, Ship::Unknown(ShipUnknown::RevertNotKnown)),
            ]
        );
    }

    /// NEX-262: the window by hour. Commits count in the hour they
    /// landed; an hour with a failed one is red; an hour with a landing
    /// not mapped yet is not read and has no count, never 0; an hour
    /// after the last sync is not read; the newest hour is read up to
    /// the sync.
    #[tokio::test]
    async fn hours_count_landings_and_leave_unread_hours_unknown() {
        use crate::landed::{FEED_LIMIT, Filter, HOUR_MS};
        let main = "refs/heads/main";
        // Minutes before T: 1h, 1h, 2h, 3h (not mapped yet), and one
        // stored in that hour too.
        let (_dir, cache) = setup(
            "landed-hours",
            vec![
                ev(60, "pr_merge", main, 'a'),
                ev(61, "pr_merge", main, 'b'),
                ev(120, "pr_merge", main, 'c'),
                ev(180, "pr_merge", main, 'd'),
                ev(181, "pr_merge", main, 'e'),
                ev(240, "pr_merge", main, 'f'),
            ],
        )
        .await;
        let commits = vec![
            commit(60, 'a', 0, PrLink::Pr(1), None),
            commit(61, 'b', 0, PrLink::Pr(2), None),
            commit(120, 'c', 0, PrLink::Pr(3), None),
            commit(181, 'e', 0, PrLink::Pr(5), None),
        ];
        let runs = vec![
            run(1, 1, "CI", 'a', "failure", 1),
            run(2, 1, "CI", 'c', "success", 1),
        ];
        let mut stored = landed(commits, &[60, 61, 120, 181], runs);
        // 4h ago: a landing too deep in the history.
        stored
            .events
            .push(("activity:240".into(), EventState::Unreached));
        cache.record_landed(stored, T, T).await.unwrap();
        let read = |now: i64| {
            let cache = cache.clone();
            async move {
                cache
                    .landed_feed(
                        Filter {
                            limit: FEED_LIMIT,
                            ..Filter::default()
                        },
                        now - 86_400_000,
                        now,
                        vec![1],
                        true,
                    )
                    .await
                    .unwrap()
                    .facts
                    .unwrap()
                    .hours
            }
        };
        let hours = read(T).await;
        let at = |ago_min: i64| {
            let h = (T - ago_min * 60_000).div_euclid(HOUR_MS) - hours.first_ms / HOUR_MS;
            hours.hours[h as usize]
        };
        assert_eq!(hours.hours.len(), 25, "24 hours and the one now");
        assert_eq!((at(60).landed, at(60).red, at(60).read), (2, true, true));
        assert_eq!(
            (at(120).landed, at(120).red, at(120).read),
            (1, false, true)
        );
        assert!(!at(180).read, "a landing not mapped yet");
        assert_eq!(at(180).landed, 0, "no count, though one is stored");
        assert!(!at(240).read, "a landing too deep");
        assert!(at(0).read, "now, up to the sync");
        assert!(at(300).read && at(300).landed == 0, "a quiet hour");
        // Two hours later, with no sync since: those hours are not read.
        let later = read(T + 2 * HOUR_MS).await;
        let last = later.hours.len() - 1;
        assert!(!later.hours[last].read && !later.hours[last - 1].read);
        // The hour of the sync is read only in part now.
        assert!(!later.hours[last - 2].read);
        assert!(later.hours[last - 3].read);
    }

    /// Review of #318: an hour is read only when the events too were read
    /// after it, not only the landings; and a landing the host dates
    /// after this clock's hour still counts in the bar.
    #[tokio::test]
    async fn hours_wait_for_the_event_read_and_keep_future_landings() {
        use crate::landed::{FEED_LIMIT, Filter, HOUR_MS};
        let main = "refs/heads/main";
        let mut future = ev(1, "pr_merge", main, 'b');
        future.occurred_at_ms = T + 10 * 60_000;
        let (_dir, cache) = setup(
            "landed-hours-events",
            vec![ev(60, "pr_merge", main, 'a'), future],
        )
        .await;
        let commits = vec![
            commit(60, 'a', 0, PrLink::Pr(1), None),
            commit(1, 'b', 0, PrLink::Pr(2), None),
        ];
        cache
            .record_landed(landed(commits, &[60, 1], vec![]), T, T)
            .await
            .unwrap();
        let read = || {
            let cache = cache.clone();
            async move {
                cache
                    .landed_feed(
                        Filter {
                            limit: FEED_LIMIT,
                            ..Filter::default()
                        },
                        T - 86_400_000,
                        T,
                        vec![1],
                        true,
                    )
                    .await
                    .unwrap()
            }
        };
        let feed = read().await;
        let hours = &feed.facts.as_ref().unwrap().hours;
        let sum: u32 = hours.hours.iter().map(|h| h.landed).sum();
        assert_eq!(u64::from(sum), feed.total, "the future landing counts too");
        // The events were read 3 hours before the landings.
        cache
            .record_repo_events(
                crate::events::RepoEvents {
                    repo_db_id: 1,
                    events: vec![],
                    etag: None,
                    complete_since_ms: Some(T - 30 * 86_400_000),
                    not_modified: true,
                    older_cursor: None,
                },
                T - 3 * HOUR_MS,
                T - 3 * HOUR_MS,
            )
            .await
            .unwrap();
        let feed = read().await;
        let hours = &feed.facts.as_ref().unwrap().hours;
        let at =
            |ms: i64| hours.hours[(ms.div_euclid(HOUR_MS) - hours.first_ms / HOUR_MS) as usize];
        assert!(!at(T - HOUR_MS).read, "after the event read");
        assert!(at(T - 5 * HOUR_MS).read, "before it");
        assert!(
            feed.synced_at_ms.is_some(),
            "the landed sync's age is unchanged"
        );
    }

    /// NEX-262: groups of hours end with the newest hour; a group is read
    /// only when each hour is, and red when one is.
    #[test]
    fn hours_merge_from_the_newest() {
        use crate::landed::{Hour, Hours};
        let h = |landed, red, read| Hour { landed, red, read };
        let hours = Hours {
            first_ms: 0,
            hours: vec![
                h(1, false, true),
                h(2, true, true),
                h(3, false, true),
                h(0, false, false),
                h(5, false, true),
                h(6, false, true),
                h(7, false, true),
            ],
        };
        // The short oldest hour joins the next group; a group not read
        // whole has no count and no red.
        assert_eq!(hours.merged(3), [h(0, false, false), h(18, false, true)]);
        assert_eq!(hours.merged(7), [h(0, false, false)]);
        assert_eq!(hours.merged(1), hours.hours);
    }

    /// NEX-262: CI time percentiles by nearest rank, and none from too
    /// few commits.
    #[test]
    fn took_takes_the_nearest_rank_from_enough_commits() {
        use crate::landed::Took;
        assert_eq!(Took::of(vec![]), Took::default());
        let two = Took::of(vec![5, 1]);
        assert_eq!((two.n, two.median_ms, two.p90_ms), (2, None, None));
        let three = Took::of(vec![9, 1, 5]);
        assert_eq!((three.median_ms, three.p90_ms), (Some(5), None));
        let ten = Took::of((1..=10).rev().collect());
        assert_eq!((ten.median_ms, ten.p90_ms), (Some(5), Some(9)));
        let eleven = Took::of((1..=11).collect());
        assert_eq!((eleven.median_ms, eleven.p90_ms), (Some(6), Some(10)));
    }

    /// NEX-262: a landed commit keeps its PR author's kind as GitHub
    /// types it; a kind not read stays unknown, never "person".
    #[tokio::test]
    async fn a_landed_pr_author_keeps_its_kind() {
        use ngt_proto::AuthorKind;
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "landed-author-kind",
            vec![
                ev(1, "pr_merge", main, 'a'),
                ev(2, "pr_merge", main, 'b'),
                ev(3, "pr_merge", main, 'd'),
            ],
        )
        .await;
        let mut bot = commit(1, 'a', 0, PrLink::Pr(1), Some("Bump"));
        bot.pr_facts.as_mut().unwrap().author_kind = AuthorKind::Bot;
        let person = commit(2, 'b', 0, PrLink::Pr(2), Some("Fix"));
        let mut unknown = commit(3, 'd', 0, PrLink::Pr(3), Some("Old"));
        unknown.pr_facts.as_mut().unwrap().author_kind = AuthorKind::Unknown;
        cache
            .record_landed(landed(vec![bot, person, unknown], &[1, 2, 3], vec![]), T, T)
            .await
            .unwrap();
        let feed = cache
            .landed_feed(
                crate::landed::Filter::default(),
                T - 86_400_000,
                T,
                vec![1],
                false,
            )
            .await
            .unwrap();
        let kind = |c: char| {
            feed.rows
                .iter()
                .find(|r| r.oid == oid(c))
                .and_then(|r| r.pr_facts.as_ref())
                .map(|f| f.author_kind)
        };
        assert_eq!(kind('a'), Some(AuthorKind::Bot));
        assert_eq!(kind('b'), Some(AuthorKind::User));
        assert_eq!(kind('d'), Some(AuthorKind::Unknown));
    }

    /// NEX-266: the failed count covers the whole window, not the rows
    /// loaded, by `ci_of`'s rule: a workflow's newest run failed, timed
    /// out or did not start; a newer pass of the same workflow, a
    /// cancelled run or another workflow's pass is not a failure.
    #[tokio::test]
    async fn the_failed_count_covers_the_window_beyond_the_rows() {
        use crate::landed::{Ci, FEED_LIMIT, Filter, MAX_FEED_LIMIT};
        let (_dir, cache) = setup(
            "landed-failed-count",
            vec![ev(1, "pr_merge", "refs/heads/main", 'a')],
        )
        .await;
        let count = FEED_LIMIT + 6;
        let sha = |i: usize| format!("{:040x}", i + 1);
        let commits = (0..count)
            .map(|i| {
                let mut c = commit(1, 'a', i as u32, PrLink::None, None);
                c.oid = sha(i);
                c
            })
            .collect();
        // Every run below is on a commit past the first FEED_LIMIT rows.
        let at = |i: usize, id: u64, workflow: u64, conclusion: &str, created: i64| {
            let mut r = run(id, workflow, "CI", 'a', conclusion, 1);
            r.head_sha = sha(i);
            r.created_at_ms = T - created * 60_000;
            r
        };
        let past = FEED_LIMIT;
        let runs = vec![
            // Failed, then a newer run of the same workflow passed.
            at(past, 1, 1, "failure", 50),
            at(past, 2, 1, "success", 40),
            // One workflow passed, another failed.
            at(past + 1, 3, 1, "success", 50),
            at(past + 1, 4, 2, "failure", 50),
            at(past + 2, 5, 1, "timed_out", 50),
            at(past + 3, 6, 1, "startup_failure", 50),
            at(past + 4, 7, 1, "cancelled", 50),
            // Passed, then a newer run of the same workflow failed.
            at(past + 5, 8, 1, "success", 50),
            at(past + 5, 9, 1, "failure", 40),
        ];
        cache
            .record_landed(landed(commits, &[1], runs), T, T)
            .await
            .unwrap();
        let feed = cache
            .landed_feed(Filter::default(), T - 86_400_000, T, vec![1], true)
            .await
            .unwrap();
        assert_eq!(feed.rows.len(), FEED_LIMIT);
        assert_eq!(feed.total, count as u64);
        assert_eq!(feed.failed, 4, "past + 1, 2, 3 and 5");
        // The same count as the rows' own CI, read whole.
        let all = cache
            .landed_feed(
                Filter {
                    limit: MAX_FEED_LIMIT,
                    ..Filter::default()
                },
                T - 86_400_000,
                T,
                vec![1],
                true,
            )
            .await
            .unwrap();
        assert_eq!(all.rows.len(), count);
        let by_rows = all.rows.iter().filter(|r| r.ci == Ci::Fail).count() as u64;
        assert_eq!(all.failed, by_rows);
    }

    /// NEX-335 (astral-sh/uv f4dc197fe): the runs list gave attempt 2,
    /// which passed; attempt 1 had failed, and ngt never saw it. Such a
    /// re-run is due once. Its earlier attempt, read from GitHub, makes
    /// it "passed on retry". A re-run whose earlier attempt ngt saw end
    /// is not due, nor a first attempt, nor a re-run already read.
    #[tokio::test]
    async fn a_rerun_whose_earlier_attempt_ngt_did_not_see_is_read_once() {
        use crate::landed::{EarlierAttempt, RunFacts};
        let main = "refs/heads/main";
        let (_dir, cache) = setup("rerun-earlier", vec![ev(1, "pr_merge", main, 'd')]).await;
        let commits = vec![commit(1, 'd', 0, PrLink::Pr(42), None)];
        let runs = vec![
            run(10, 1, "CI", 'd', "success", 2),
            run(11, 2, "Lint", 'd', "success", 3),
            run(12, 3, "Docs", 'd', "success", 1),
            run(13, 4, "Tests", 'd', "failure", 1),
            run(14, 5, "Bench", 'd', "failure", 2),
        ];
        cache
            .record_landed(landed(commits, &[1], runs), T, T)
            .await
            .unwrap();
        // ngt sees the re-run of "Tests" pass: its earlier attempt is known.
        cache
            .record_landed(
                landed(vec![], &[], vec![run(13, 4, "Tests", 'd', "success", 2)]),
                T + 1,
                T + 1,
            )
            .await
            .unwrap();
        let due = |cache: Cache| async move {
            cache
                .landed_work(1, T - crate::landed::REACH.as_millis() as i64, T)
                .await
                .unwrap()
                .earlier_due
        };
        assert_eq!(due(cache.clone()).await, [(11, 3), (10, 2)]);
        let mut read = landed(vec![], &[], vec![]);
        read.run_facts = RunFacts {
            earlier: vec![
                EarlierAttempt {
                    run_id: 10,
                    attempt: 2,
                    failed: true,
                },
                EarlierAttempt {
                    run_id: 11,
                    attempt: 3,
                    failed: false,
                },
            ],
            jobs: vec![],
        };
        cache.record_landed(read, T + 2, T + 2).await.unwrap();
        assert!(due(cache.clone()).await.is_empty(), "each is read once");
        let feed = cache
            .landed_feed(
                crate::landed::Filter::default(),
                T - 86_400_000,
                T + 2,
                vec![1],
                true,
            )
            .await
            .unwrap();
        let row = feed.rows.iter().find(|r| r.oid == oid('d')).unwrap();
        assert_eq!(row.passed_on_retry, ["CI", "Tests"]);
    }

    /// Review of #493: ngt stored attempt 1 of run 10, which passed;
    /// the list then gave attempt 3. Attempt 2 was never seen, so it is
    /// due. Run 11 went from attempt 1 to 2 in ngt's sight: not due.
    #[tokio::test]
    async fn a_skipped_attempt_is_not_known() {
        let main = "refs/heads/main";
        let (_dir, cache) = setup("rerun-skipped", vec![ev(1, "pr_merge", main, 'd')]).await;
        let commits = vec![commit(1, 'd', 0, PrLink::Pr(42), None)];
        let runs = vec![
            run(10, 1, "CI", 'd', "success", 1),
            run(11, 2, "Lint", 'd', "success", 1),
        ];
        cache
            .record_landed(landed(commits, &[1], runs), T, T)
            .await
            .unwrap();
        let rerun = vec![
            run(10, 1, "CI", 'd', "success", 3),
            run(11, 2, "Lint", 'd', "success", 2),
        ];
        cache
            .record_landed(landed(vec![], &[], rerun), T + 1, T + 1)
            .await
            .unwrap();
        let due = cache
            .landed_work(1, T - crate::landed::REACH.as_millis() as i64, T)
            .await
            .unwrap()
            .earlier_due;
        assert_eq!(due, [(10, 3)]);
    }

    /// NEX-335 (astral-sh/uv da84b72aa): CI failed on b; on c it passed
    /// only on a re-run, after its first attempt failed. The red line on b
    /// says "passed on retry at c", never "green again at c".
    #[tokio::test]
    async fn a_pass_on_a_rerun_is_not_green_again() {
        use crate::landed::{ChainUpdate, Ci, EarlierAttempt, RunFacts};
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "rerun-not-green-again",
            vec![
                ev(1, "push", main, 'c'),
                ev(2, "push", main, 'b'),
                ev(3, "push", main, 'a'),
            ],
        )
        .await;
        let mut first = landed(
            vec![
                commit(1, 'c', 0, PrLink::None, None),
                commit(2, 'b', 0, PrLink::None, None),
                commit(3, 'a', 0, PrLink::None, None),
            ],
            &[1, 2, 3],
            vec![
                run(30, 1, "CI", 'a', "success", 1),
                run(31, 1, "CI", 'b', "failure", 1),
                run(32, 1, "CI", 'c', "success", 2),
            ],
        );
        first.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: vec![(oid('c'), 3), (oid('b'), 2), (oid('a'), 1)],
        });
        cache.record_landed(first, T, T).await.unwrap();
        let mut read = landed(vec![], &[], vec![]);
        read.run_facts = RunFacts {
            earlier: vec![EarlierAttempt {
                run_id: 32,
                attempt: 2,
                failed: true,
            }],
            jobs: vec![],
        };
        cache.record_landed(read, T + 1, T + 1).await.unwrap();
        let feed = cache
            .landed_feed(
                crate::landed::Filter::default(),
                T - 86_400_000,
                T + 1,
                vec![1],
                true,
            )
            .await
            .unwrap();
        let b = feed.rows.iter().find(|r| r.oid == oid('b')).unwrap();
        assert_eq!(b.ci, Ci::Fail);
        let red = &b.red[0];
        assert_eq!(
            (
                red.green_again.clone(),
                red.green_on_retry.clone(),
                red.still_red
            ),
            (None, Some(oid('c')), false)
        );
    }

    /// NEX-316: main health over the window, from stored rows only, in
    /// two repos. In org/repo1, CI turned red before the window (b), a
    /// cancelled run inside the streak (d) settles nothing, and e fixes
    /// it; f fails and g passes on a re-run, which ends that streak. Lint
    /// runs only on some commits (a `paths` filter): the commits without
    /// a run are skipped, never green. In org/repo2 the runs list reaches
    /// back only to q: o's run passed, but CI's streak crosses p, whose
    /// runs it does not reach, so its start and time are not known;
    /// Buildkite's comes from the stored rollups.
    #[tokio::test]
    async fn health_streaks_follow_the_stored_runs_in_two_repos() {
        use crate::landed::health::{How, Now, Skip};
        use crate::landed::{AttemptJobs, ChainUpdate, EarlierAttempt, RollupChecks, RunFacts};
        let main = "refs/heads/main";
        let ids = [80, 70, 50, 45, 40, 30, 20, 10];
        let shas = ['a', 'b', 'c', 'd', 'e', 'f', '1', '2'];
        let (_dir, cache) = setup(
            "health-two-repos",
            ids.iter()
                .zip(shas)
                .map(|(id, c)| ev(*id, "pr_merge", main, c))
                .collect(),
        )
        .await;
        let commits = ids
            .iter()
            .zip(shas)
            .map(|(id, c)| commit(*id, c, 0, PrLink::Pr(*id), None))
            .collect();
        let mut runs = vec![
            run(1, 1, "CI", 'a', "success", 1),
            run(2, 1, "CI", 'b', "failure", 1),
            run(3, 1, "CI", 'c', "failure", 1),
            run(4, 1, "CI", 'd', "cancelled", 1),
            run(5, 1, "CI", 'e', "success", 1),
            run(6, 1, "CI", 'f', "failure", 1),
            run(7, 1, "CI", '1', "success", 2),
            run(8, 1, "CI", '2', "success", 1),
            run(9, 2, "Lint", 'a', "success", 1),
            run(10, 2, "Lint", 'c', "failure", 1),
            run(11, 2, "Lint", 'f', "success", 1),
        ];
        for r in &mut runs {
            r.created_at_ms = T - 90 * 60_000 + r.run_id as i64;
        }
        let mut l = landed(commits, &ids, runs);
        l.push = Some(crate::landed::RunsRead {
            etag: None,
            since_ms: Some(T - 86_400_000),
        });
        l.queue = l.push.clone();
        l.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: shas
                .iter()
                .enumerate()
                .map(|(i, c)| (oid(*c), i as i64 + 1))
                .collect(),
        });
        cache.record_landed(l, T, T).await.unwrap();
        let mut facts = landed(vec![], &[], vec![]);
        facts.run_facts = RunFacts {
            earlier: vec![EarlierAttempt {
                run_id: 7,
                attempt: 2,
                failed: true,
            }],
            jobs: vec![AttemptJobs {
                run_id: 4,
                attempt: 1,
                jobs: 3,
            }],
        };
        cache.record_landed(facts, T, T).await.unwrap();
        // org/repo2: the runs list holds every run only from q on.
        cache
            .record_section_fetch(fetch("s2", T - 1, true, vec![pr(2, 9, "Nine", 10)]))
            .await
            .unwrap();
        let ev2 = |id: u64, c: char| EventRecord {
            repo_db_id: 2,
            ..ev(id, "pr_merge", main, c)
        };
        cache
            .record_repo_events(
                RepoEvents {
                    repo_db_id: 2,
                    events: vec![ev2(58, 'o'), ev2(55, 'p'), ev2(50, 'q'), ev2(35, 'r')],
                    etag: None,
                    complete_since_ms: Some(T - 30 * 86_400_000),
                    not_modified: false,
                    older_cursor: None,
                },
                T,
                T,
            )
            .await
            .unwrap();
        let mut l = landed(
            vec![
                commit(58, 'o', 0, PrLink::Pr(58), None),
                commit(55, 'p', 0, PrLink::Pr(55), None),
                commit(50, 'q', 0, PrLink::Pr(50), None),
                commit(35, 'r', 0, PrLink::Pr(35), None),
            ],
            &[58, 55, 50, 35],
            vec![
                // o's run is stored from an earlier read; p's is not.
                run(19, 3, "CI", 'o', "success", 1),
                run(20, 3, "CI", 'q', "failure", 1),
                run(21, 3, "CI", 'r', "success", 1),
            ],
        );
        l.repo_db_id = 2;
        l.push = Some(crate::landed::RunsRead {
            etag: None,
            since_ms: Some(T - 52 * 60_000),
        });
        l.queue = l.push.clone();
        l.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: vec![(oid('o'), 1), (oid('p'), 2), (oid('q'), 3), (oid('r'), 4)],
        });
        l.rollups.states = vec![
            rollup('o', Some("SUCCESS")),
            rollup('p', Some("SUCCESS")),
            rollup('q', Some("FAILURE")),
            rollup('r', Some("SUCCESS")),
        ];
        l.rollups.checks = vec![RollupChecks {
            oid: oid('q'),
            failed: vec![failed_check("buildkite/app")],
            push: vec![failed_check("CI")],
        }];
        cache.record_landed(l, T, T).await.unwrap();
        let since = T - 60 * 60_000;
        let feed = cache
            .landed_feed(crate::landed::Filter::default(), since, T, vec![1, 2], true)
            .await
            .unwrap();
        let health = feed.facts.unwrap().health;
        let at = |id: i64| T - id * 60_000;
        let rows: Vec<(&str, &str, Now, usize)> = health
            .checks
            .iter()
            .map(|c| (c.repo.as_str(), c.name.as_str(), c.now, c.streaks.len()))
            .collect();
        assert_eq!(
            rows,
            [
                ("org/repo1", "CI", Now::Green, 2),
                ("org/repo1", "Lint", Now::Green, 1),
                ("org/repo2", "buildkite/app", Now::Green, 1),
                ("org/repo2", "CI", Now::Green, 1),
            ]
        );
        let ci = &health.checks[0];
        // Newest first: f, passed on a re-run at g; then b, before the
        // window, through the cancelled d to e.
        let (retry, before) = (&ci.streaks[0], &ci.streaks[1]);
        assert_eq!(retry.from.oid, oid('f'));
        assert_eq!(
            retry.to.as_ref().map(|(p, h)| (p.oid.clone(), *h)),
            Some((oid('1'), How::Retry))
        );
        assert_eq!(retry.red_ms(since, T), Some(10 * 60_000));
        assert_eq!(before.from.oid, oid('b'));
        assert!(before.before(since));
        assert_eq!(before.red_since_ms(), Some(at(70)));
        assert_eq!(before.red, 2);
        assert_eq!(
            before
                .skipped
                .iter()
                .map(|(p, w)| (p.oid.clone(), *w))
                .collect::<Vec<_>>(),
            [(oid('d'), Skip::Cancelled)]
        );
        assert_eq!(before.green_at_ms(), Some(at(40)));
        assert_eq!(before.red_ms(since, T), Some(20 * 60_000));
        assert_eq!(ci.retries, Some(1));
        assert_eq!(ci.last_fix().map(|p| p.oid.clone()), Some(oid('e')));
        assert_eq!(ci.since.as_ref().map(|p| p.oid.clone()), Some(oid('1')));
        let lint = &health.checks[1];
        let s = &lint.streaks[0];
        assert!(s.start_known, "b has no Lint run: skipped, not green");
        assert_eq!((s.from.oid.clone(), s.red), (oid('c'), 1));
        assert_eq!(
            s.skipped
                .iter()
                .map(|(p, w)| (p.oid.clone(), *w))
                .collect::<Vec<_>>(),
            [(oid('d'), Skip::NoRun), (oid('e'), Skip::NoRun)]
        );
        assert_eq!(s.to.as_ref().map(|(p, _)| p.oid.clone()), Some(oid('f')));
        let cut = &health.checks[3].streaks[0];
        assert!(
            !cut.start_known,
            "o passed, but p is older than the runs list: it may have failed there"
        );
        assert_eq!(cut.red_ms(since, T), None);
        assert_eq!(health.checks[3].retries, Some(0));
        let kite = &health.checks[2];
        assert_eq!(kite.retries, None, "re-runs outside Actions are not read");
        assert!(kite.streaks[0].start_known);
        assert_eq!(kite.streaks[0].red_ms(since, T), Some(15 * 60_000));
        assert_eq!(
            health.red_ms(since, T),
            None,
            "repo2's CI time is not known"
        );
        assert_eq!(health.streaks().count(), 5);
    }

    /// NEX-378: a feed read with the window's facts reads the chains'
    /// runs once, for its rows, its branches and Health; a read without
    /// them, and the `:ci` board, read each repo's runs alone. Both give
    /// the same rows and branches, also where a bound on the runs would
    /// cut: a streak that turned red 35 days ago, past `REACH`, after a
    /// green run 40 days ago; a run at the reach's edge; a run created
    /// before its landing (a clock step); a newest run cancelled before
    /// any job; a pass on a re-run; a renamed workflow; a merge queue's
    /// run off the chain; two repos with the same workflow ID. The last
    /// sync was 10 days ago, so the prune kept the old runs.
    #[tokio::test]
    async fn red_streaks_from_one_read_equal_the_repo_reads() {
        use crate::landed::{AttemptJobs, ChainUpdate, EarlierAttempt, RunFacts, RunsRead};
        const MIN: i64 = 60_000;
        const DAY: i64 = 86_400_000;
        let main = "refs/heads/main";
        let synced = T - 10 * DAY;
        // Minutes before T, oldest first: event ID and commit.
        let chain = [
            (57_500, 'a'),
            (50_400, 'b'),
            (43_201, 'e'),
            (43_199, 'f'),
            (28_800, 'c'),
            (20_000, 'g'),
            (19_000, 'h'),
            (18_000, 'i'),
            (17_000, 'j'),
        ];
        let (_dir, cache) = setup(
            "one-runs-read",
            chain
                .iter()
                .map(|(id, c)| ev(*id, "pr_merge", main, *c))
                .collect(),
        )
        .await;
        let at = |id: u64| T - id as i64 * MIN;
        let ran =
            |id: u64, wf: u64, name: &str, c: char, conclusion: &str, created: i64| WorkflowRun {
                created_at_ms: created,
                ..run(id, wf, name, c, conclusion, 1)
            };
        let mut runs = vec![
            ran(1, 1, "CI", 'a', "success", at(57_500) + MIN),
            ran(2, 1, "CI", 'b', "failure", at(50_400) + MIN),
            // At the reach's edge, on a landing just past it.
            ran(
                3,
                1,
                "CI",
                'e',
                "failure",
                T - crate::landed::REACH.as_millis() as i64,
            ),
            ran(4, 1, "CI", 'f', "failure", at(43_199) + MIN),
            ran(5, 2, "Lint", 'f', "failure", at(43_199) + MIN),
            // Cancelled before any job: no run, the failure stands.
            ran(6, 2, "Lint", 'f', "cancelled", at(43_199) + 2 * MIN),
            // Created before its landing: a clock step.
            ran(7, 1, "CI", 'c', "failure", at(28_800) - 5 * MIN),
            ran(8, 1, "CI", 'g', "failure", at(20_000) + MIN),
            WorkflowRun {
                attempt: 2,
                ..ran(9, 1, "CI", 'h', "success", at(19_000) + MIN)
            },
            ran(10, 1, "CI", 'i', "failure", at(18_000) + MIN),
            ran(11, 1, "Build", 'j', "success", at(17_000) + MIN),
            ran(12, 2, "Lint", 'j', "success", at(17_000) + MIN),
        ];
        // A merge queue's run on a commit off the chain.
        runs.push(WorkflowRun {
            event: "merge_group".into(),
            ..ran(13, 1, "CI", 'q', "success", at(20_000) + MIN)
        });
        let ids: Vec<u64> = chain.iter().map(|(id, _)| *id).collect();
        let commits = chain
            .iter()
            .map(|(id, c)| commit(*id, *c, 0, PrLink::Pr(*id), None))
            .collect();
        let complete = Some(RunsRead {
            etag: None,
            since_ms: Some(T - 45 * DAY),
        });
        let mut l = landed(commits, &ids, runs);
        l.push = complete.clone();
        l.queue = complete.clone();
        l.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: chain
                .iter()
                .enumerate()
                .map(|(i, (_, c))| (oid(*c), i as i64 + 1))
                .collect(),
        });
        cache.record_landed(l, synced, synced).await.unwrap();
        let mut facts = landed(vec![], &[], vec![]);
        facts.run_facts = RunFacts {
            earlier: vec![EarlierAttempt {
                run_id: 9,
                attempt: 2,
                failed: true,
            }],
            jobs: vec![AttemptJobs {
                run_id: 6,
                attempt: 1,
                jobs: 0,
            }],
        };
        cache.record_landed(facts, synced, synced).await.unwrap();
        // org/repo2: red since 35 days ago, past `REACH`, and red now; a
        // newer landing `p` whose CI still runs sits above the red tip, so
        // `ci::branch` reads the newest settled row, not the first one.
        cache
            .record_section_fetch(fetch("s2", T - 1, true, vec![pr(2, 9, "Nine", 10)]))
            .await
            .unwrap();
        let two = [(57_000, 'k'), (50_000, 'm'), (16_000, 'n'), (15_000, 'p')];
        cache
            .record_repo_events(
                RepoEvents {
                    repo_db_id: 2,
                    events: two
                        .iter()
                        .map(|(id, c)| EventRecord {
                            repo_db_id: 2,
                            ..ev(*id, "pr_merge", main, *c)
                        })
                        .collect(),
                    etag: None,
                    complete_since_ms: Some(T - 45 * DAY),
                    not_modified: false,
                    older_cursor: None,
                },
                synced,
                synced,
            )
            .await
            .unwrap();
        let mut l = landed(
            two.iter()
                .map(|(id, c)| commit(*id, *c, 0, PrLink::Pr(*id), None))
                .collect(),
            &two.map(|(id, _)| id),
            vec![
                ran(20, 1, "CI", 'k', "success", at(57_000) + MIN),
                ran(21, 1, "CI", 'm', "failure", at(50_000) + MIN),
                ran(22, 1, "CI", 'n', "failure", at(16_000) + MIN),
                WorkflowRun {
                    status: "in_progress".into(),
                    conclusion: None,
                    ..ran(23, 1, "CI", 'p', "success", at(15_000) + MIN)
                },
            ],
        );
        l.repo_db_id = 2;
        l.push = complete.clone();
        l.queue = complete;
        l.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: vec![(oid('k'), 1), (oid('m'), 2), (oid('n'), 3), (oid('p'), 4)],
        });
        cache.record_landed(l, synced, synced).await.unwrap();
        let read = |facts: bool| {
            cache.landed_feed(
                crate::landed::Filter::default(),
                T - 15 * DAY,
                T,
                vec![1, 2],
                facts,
            )
        };
        let one = read(true).await.unwrap();
        let each = read(false).await.unwrap();
        assert_eq!(one.rows.len(), 6);
        assert_eq!(one.rows, each.rows);
        // g's streak reaches back past `REACH` to a's green run.
        let g = one.rows.iter().find(|r| r.oid == oid('g')).unwrap();
        assert_eq!(
            g.red
                .iter()
                .map(|w| (w.red_since.clone(), w.last_green.clone()))
                .collect::<Vec<_>>(),
            [(Some(oid('b')), Some(oid('a')))]
        );
        // The branches, as the `:ci` board reads them repo by repo.
        let board = cache.ci_board(vec![1, 2], None, 50, T).await.unwrap();
        let main = one.facts.unwrap().main;
        assert_eq!(main.red, board.red);
        assert_eq!(
            main.red
                .iter()
                .map(|b| (b.tip.oid.clone(), b.red_since.clone()))
                .collect::<Vec<_>>(),
            [(
                oid('n'),
                crate::ci::RedSince::Commit {
                    oid: oid('m'),
                    at_ms: Some(at(50_000))
                }
            )]
        );
    }

    /// NEX-378: the window's count of failed landings looks up only the
    /// failed runs (`runs_failed`), and its count of landing events not
    /// mapped reads only the branch's landing events (`events_landings`),
    /// on a fresh cache and with the busy cache's statistics. SQLite uses
    /// a partial index only when the query's condition is the index's,
    /// word for word: a change to `failed_ci` or `LANDING_KINDS` alone
    /// makes these reads every run and every event of the window again.
    #[tokio::test]
    async fn the_window_counts_use_their_partial_indexes() {
        let main = "refs/heads/main";
        let (_dir, cache) = setup("landed-plans", vec![ev(10, "pr_merge", main, 'a')]).await;
        cache
            .record_landed(
                landed(
                    vec![commit(10, 'a', 0, PrLink::Pr(10), None)],
                    &[10],
                    vec![run(1, 1, "CI", 'a', "failure", 1)],
                ),
                T,
                T,
            )
            .await
            .unwrap();
        async fn plans(cache: &Cache) -> (Vec<String>, Vec<String>) {
            cache
                .call(|conn| {
                    let plan = |sql: &str| -> Vec<String> {
                        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
                        stmt.query_map(rusqlite::params_from_iter(vec![None::<i64>; 4]), |r| {
                            r.get::<_, String>(3)
                        })
                        .unwrap()
                        .map(Result::unwrap)
                        .collect()
                    };
                    Ok((
                        plan(&read::landed_counts_sql(&read::landed_scope(None))),
                        plan(&read::landing_events_sql()),
                    ))
                })
                .await
                .unwrap()
        }
        let check = |(counts, events): (Vec<String>, Vec<String>)| {
            assert!(
                counts.iter().any(|l| l.contains("USING INDEX runs_failed")),
                "{counts:?}"
            );
            assert!(
                events
                    .iter()
                    .any(|l| l.starts_with("SEARCH e USING INDEX events_landings")),
                "{events:?}"
            );
        };
        check(plans(&cache).await);
        // The statistics of the busy cache (`an_old_busy_cache_reads_fast`).
        cache
            .call(|conn| {
                conn.execute_batch(
                    "ANALYZE;
                     DELETE FROM sqlite_stat1
                     WHERE tbl IN ('events', 'workflow_runs', 'landed_commits');
                     INSERT INTO sqlite_stat1 VALUES
                       ('workflow_runs', 'runs_failed', '2700 90 3'),
                       ('workflow_runs', 'runs_by_commit', '27000 900 3'),
                       ('events', 'events_landings', '27000 900 900 1'),
                       ('events', 'events_seq', '108000 1'),
                       ('events', 'events_time', '108000 30'),
                       ('events', 'events_repo_time', '108000 3600 1'),
                       ('events', 'sqlite_autoindex_events_1', '108000 1'),
                       ('landed_commits', 'landed_by_event', '9000 1'),
                       ('landed_commits', 'sqlite_autoindex_landed_commits_1', '9000 300 1');
                     ANALYZE sqlite_schema;",
                )
                .map_err(|e| crate::Error::cache("fake statistics", e))
            })
            .await
            .unwrap();
        check(plans(&cache).await);
    }

    /// NEX-316 live check (oven-sh/bun, 2026-11-12): the stored chain
    /// reached back only part of the window, and older landings, some of
    /// them red, were stored off it. The walk sees only the chain, so a
    /// streak there is not seen: the check's counts are "at least" and
    /// the window's red time is not known, never a sum that leaves them
    /// out. What the chain holds keeps its facts.
    #[tokio::test]
    async fn landings_below_the_stored_chain_make_health_not_complete() {
        use crate::landed::ChainUpdate;
        let main = "refs/heads/main";
        let ids = [50, 45, 40, 30, 20];
        let shas = ['a', 'b', 'c', 'd', 'e'];
        let (_dir, cache) = setup(
            "health-below-chain",
            ids.iter()
                .zip(shas)
                .map(|(id, c)| ev(*id, "pr_merge", main, c))
                .collect(),
        )
        .await;
        let commits = ids
            .iter()
            .zip(shas)
            .map(|(id, c)| commit(*id, c, 0, PrLink::Pr(*id), None))
            .collect();
        let runs = vec![
            run(1, 1, "CI", 'a', "failure", 1),
            run(2, 1, "CI", 'b', "success", 1),
            run(3, 1, "CI", 'c', "success", 1),
            run(4, 1, "CI", 'd', "failure", 1),
            run(5, 1, "CI", 'e', "success", 1),
        ];
        let mut l = landed(commits, &ids, runs);
        l.push = Some(crate::landed::RunsRead {
            etag: None,
            since_ms: Some(T - 86_400_000),
        });
        l.queue = l.push.clone();
        // a and b landed, but the chain holds only c, d and e.
        l.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: vec![(oid('c'), 1), (oid('d'), 2), (oid('e'), 3)],
        });
        cache.record_landed(l, T, T).await.unwrap();
        let since = T - 60 * 60_000;
        let feed = cache
            .landed_feed(crate::landed::Filter::default(), since, T, vec![1], true)
            .await
            .unwrap();
        let health = feed.facts.unwrap().health;
        let ci = &health.checks[0];
        assert_eq!(ci.streaks.len(), 1, "a's streak is not on the chain");
        assert!(ci.streaks[0].start_known, "c passed right before d");
        assert!(!ci.complete, "a streak below the chain is not seen");
        assert_eq!(health.red_ms(since, T), None);
    }

    fn rollup(c: char, state: Option<&str>) -> RollupRead {
        RollupRead {
            oid: oid(c),
            state: state.map(Into::into),
            found: true,
        }
    }

    fn failed_check(name: &str) -> crate::landed::FailedCheck {
        crate::landed::FailedCheck {
            name: name.into(),
            failed: 1,
        }
    }

    /// NEX-333 (oven-sh/bun 750f232af, astral-sh/ruff b9959a1): the runs
    /// list holds only push and merge-queue workflows, and they passed.
    /// GitHub's rollup counts every check: a failing Buildkite status or
    /// CodSpeed check fails the landing, and the row names it; a commit
    /// inside the push takes its tip's. A pending status is running; a
    /// rollup not read yet is unknown, never passing; no checks at all
    /// stays "no runs". The window's count, and `C`'s runs, agree. A sync
    /// whose rollup read failed keeps what is stored; a new state drops
    /// the old names.
    #[tokio::test]
    async fn every_check_counts_in_a_landings_ci() {
        use crate::landed::{Ci, RollupChecks, RollupsRead};
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "every-check",
            vec![
                ev(1, "pr_merge", main, 'd'),
                ev(2, "pr_merge", main, 'e'),
                ev(3, "pr_merge", main, 'f'),
                ev(4, "push", main, 'b'),
                ev(5, "pr_merge", main, 'c'),
            ],
        )
        .await;
        let commits = vec![
            commit(1, 'd', 0, PrLink::Pr(42), None),
            commit(2, 'e', 0, PrLink::Pr(43), None),
            commit(3, 'f', 0, PrLink::Pr(44), None),
            commit(4, 'b', 0, PrLink::None, None),
            commit(4, '1', 1, PrLink::None, None),
            commit(5, 'c', 0, PrLink::Pr(45), None),
        ];
        let runs = vec![
            run(10, 1, "CI", 'd', "success", 1),
            run(11, 1, "CI", 'e', "success", 1),
            run(12, 1, "CI", 'f', "success", 1),
            run(13, 1, "CI", 'b', "success", 1),
        ];
        let mut l = landed(commits, &[1, 2, 3, 4, 5], runs);
        l.push = Some(crate::landed::RunsRead {
            etag: None,
            since_ms: Some(T - 86_400_000),
        });
        l.queue = l.push.clone();
        l.rollups = RollupsRead {
            states: vec![
                rollup('d', Some("FAILURE")),
                rollup('e', Some("PENDING")),
                rollup('b', Some("FAILURE")),
                rollup('1', None),
                rollup('c', None),
            ],
            checks: vec![
                RollupChecks {
                    oid: oid('d'),
                    failed: vec![failed_check("buildkite/bun")],
                    push: Vec::new(),
                },
                RollupChecks {
                    oid: oid('b'),
                    failed: vec![failed_check("CodSpeed")],
                    push: Vec::new(),
                },
            ],
        };
        cache.record_landed(l, T, T).await.unwrap();
        let feed = |cache: Cache| async move {
            cache
                .landed_feed(
                    crate::landed::Filter::default(),
                    T - 86_400_000,
                    T,
                    vec![1],
                    true,
                )
                .await
                .unwrap()
        };
        let got = feed(cache.clone()).await;
        let by = |c: char| {
            let r = got.rows.iter().find(|r| r.oid == oid(c)).unwrap();
            (r.ci, r.failed_checks.clone(), r.ci_on.clone())
        };
        assert_eq!(
            by('d'),
            (Ci::Fail, vec![failed_check("buildkite/bun")], None)
        );
        assert_eq!(by('e'), (Ci::Running, vec![], None));
        assert_eq!(by('f'), (Ci::Unknown, vec![], None), "not read: unknown");
        assert_eq!(by('b'), (Ci::Fail, vec![failed_check("CodSpeed")], None));
        assert_eq!(
            by('1'),
            (Ci::Fail, vec![failed_check("CodSpeed")], Some(oid('b')))
        );
        assert_eq!(by('c'), (Ci::NoRuns, vec![], None));
        assert_eq!(got.failed, 3, "the window counts d, b and 1");
        let runs = cache
            .landing_runs(got.rows[0].repo.clone(), oid('d'))
            .await
            .unwrap();
        assert_eq!(
            (runs.ci, runs.failed_checks),
            (Ci::Fail, vec![failed_check("buildkite/bun")])
        );
        // The rollup read failed: nothing changes.
        cache
            .record_landed(landed(vec![], &[], vec![]), T + 1, T + 1)
            .await
            .unwrap();
        let again = feed(cache.clone()).await;
        assert_eq!(again.rows, got.rows);
        assert_eq!(again.failed, 3);
        // Buildkite passed on a re-run: the names of the failure go.
        let mut l = landed(vec![], &[], vec![]);
        l.rollups.states = vec![rollup('d', Some("SUCCESS"))];
        cache.record_landed(l, T + 2, T + 2).await.unwrap();
        let after = feed(cache.clone()).await;
        let d = after.rows.iter().find(|r| r.oid == oid('d')).unwrap();
        assert_eq!((d.ci, d.failed_checks.clone()), (Ci::Pass, vec![]));
        assert_eq!(after.failed, 2);
    }

    /// NEX-356 (astral-sh/uv eecb251e, 2026-10-29): a landing older
    /// than the runs list's reach failed in a push workflow. The rollup's
    /// contexts name it ("CI"), as the runs would. Where the runs are
    /// stored they name it, so the rollup's push names stay out.
    #[tokio::test]
    async fn a_failure_beyond_the_runs_names_its_push_workflow() {
        use crate::landed::{Ci, RollupChecks};
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "failure-beyond-runs",
            vec![ev(1, "pr_merge", main, 'e'), ev(2, "pr_merge", main, 'd')],
        )
        .await;
        let ci = |failed| crate::landed::FailedCheck {
            name: "CI".into(),
            failed,
        };
        let mut l = landed(
            vec![
                commit(1, 'e', 0, PrLink::Pr(43), None),
                commit(2, 'd', 0, PrLink::Pr(42), None),
            ],
            &[1, 2],
            vec![run(10, 1, "CI", 'e', "failure", 1)],
        );
        l.rollups.states = vec![rollup('e', Some("FAILURE")), rollup('d', Some("FAILURE"))];
        l.rollups.checks = vec![
            RollupChecks {
                oid: oid('e'),
                failed: vec![],
                push: vec![ci(1)],
            },
            RollupChecks {
                oid: oid('d'),
                failed: vec![failed_check("buildkite/bun")],
                push: vec![ci(2)],
            },
        ];
        cache.record_landed(l, T, T).await.unwrap();
        let got = cache
            .landed_feed(
                crate::landed::Filter::default(),
                T - 86_400_000,
                T,
                vec![1],
                true,
            )
            .await
            .unwrap();
        let by = |c: char| {
            let r = got.rows.iter().find(|r| r.oid == oid(c)).unwrap();
            (r.ci, r.failed.clone(), r.failed_checks.clone())
        };
        assert_eq!(by('e'), (Ci::Fail, vec!["CI".to_owned()], vec![]));
        assert_eq!(
            by('d'),
            (Ci::Fail, vec![], vec![failed_check("buildkite/bun"), ci(2)])
        );
        let runs = cache
            .landing_runs(got.rows[0].repo.clone(), oid('d'))
            .await
            .unwrap();
        assert_eq!(
            runs.failed_checks,
            [failed_check("buildkite/bun"), ci(2)],
            "the preview says what the row says"
        );
        // Names are read with both lists; none is due again.
        let w = cache
            .landed_work(1, T - crate::landed::REACH.as_millis() as i64, T + 1)
            .await
            .unwrap();
        assert_eq!(w.checks_due, Vec::<String>::new());
    }

    /// NEX-356 (oven-sh/bun, astral-sh/ruff): a main that is red only
    /// through a check the runs list does not hold (Buildkite, CodSpeed)
    /// is red since the stored rollups say: the first commit that failed
    /// that check after the last rollup that passed. A commit that failed
    /// only in another check says nothing of this one. The `:ci` board
    /// and the red line read it as they read a red workflow.
    #[tokio::test]
    async fn a_main_red_in_another_check_says_since_when() {
        use crate::landed::{ChainUpdate, Ci, RollupChecks};
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "red-in-another-check",
            vec![
                ev(1, "push", main, 'd'),
                ev(2, "push", main, 'c'),
                ev(3, "push", main, 'b'),
                ev(4, "push", main, 'a'),
            ],
        )
        .await;
        let commits = vec![
            commit(1, 'd', 0, PrLink::None, None),
            commit(2, 'c', 0, PrLink::None, None),
            commit(3, 'b', 0, PrLink::None, None),
            commit(4, 'a', 0, PrLink::None, None),
        ];
        let runs = ['a', 'b', 'c', 'd']
            .iter()
            .enumerate()
            .map(|(i, c)| run(20 + i as u64, 1, "CI", *c, "success", 1))
            .collect();
        let mut l = landed(commits, &[1, 2, 3, 4], runs);
        l.push = Some(crate::landed::RunsRead {
            etag: None,
            since_ms: Some(T - 86_400_000),
        });
        l.queue = l.push.clone();
        l.chain = Some(ChainUpdate {
            reset: false,
            cut_above: None,
            rows: vec![(oid('d'), 4), (oid('c'), 3), (oid('b'), 2), (oid('a'), 1)],
        });
        l.rollups.states = vec![
            rollup('a', Some("SUCCESS")),
            rollup('b', Some("FAILURE")),
            rollup('c', Some("FAILURE")),
            rollup('d', Some("FAILURE")),
        ];
        let checks = |c: char, name: &str| RollupChecks {
            oid: oid(c),
            failed: vec![failed_check(name)],
            push: vec![],
        };
        l.rollups.checks = vec![
            checks('b', "buildkite/bun"),
            checks('c', "CodSpeed"),
            checks('d', "buildkite/bun"),
        ];
        cache.record_landed(l, T, T).await.unwrap();
        let got = cache
            .landed_feed(
                crate::landed::Filter::default(),
                T - 86_400_000,
                T,
                vec![1],
                true,
            )
            .await
            .unwrap();
        let d = got.rows.iter().find(|r| r.oid == oid('d')).unwrap();
        assert_eq!(d.ci, Ci::Fail);
        let red: Vec<_> = d
            .red
            .iter()
            .map(|w| {
                (
                    w.name.as_str(),
                    w.red_since.clone(),
                    w.last_green.clone(),
                    w.changes_total,
                    w.first_red_at_ms,
                )
            })
            .collect();
        assert_eq!(
            red,
            [(
                "buildkite/bun",
                Some(oid('b')),
                Some(oid('a')),
                1,
                Some(T - 3 * 60_000)
            )]
        );
        let branch = crate::ci::branch(&got.rows, T).unwrap();
        assert_eq!(
            branch.red_since,
            crate::ci::RedSince::Commit {
                oid: oid('b'),
                at_ms: Some(T - 3 * 60_000)
            }
        );
    }

    /// NEX-356 (astral-sh/uv 588a741): the preview of a commit inside a
    /// push shows its tip's runs and CI, as its row does (NEX-335).
    #[tokio::test]
    async fn the_preview_of_a_commit_inside_a_push_shows_the_tips_runs() {
        use crate::landed::Ci;
        let main = "refs/heads/main";
        let (_dir, cache) = setup("inside-push-preview", vec![ev(1, "push", main, 'b')]).await;
        let mut l = landed(
            vec![
                commit(1, 'b', 0, PrLink::None, None),
                commit(1, '1', 1, PrLink::None, None),
            ],
            &[1],
            vec![run(10, 1, "CI", 'b', "failure", 1)],
        );
        l.push = Some(crate::landed::RunsRead {
            etag: None,
            since_ms: Some(T - 86_400_000),
        });
        l.queue = l.push.clone();
        cache.record_landed(l, T, T).await.unwrap();
        let got = cache
            .landed_feed(
                crate::landed::Filter::default(),
                T - 86_400_000,
                T,
                vec![1],
                true,
            )
            .await
            .unwrap();
        let row = got.rows.iter().find(|r| r.oid == oid('1')).unwrap();
        assert_eq!((row.ci, row.ci_on.clone()), (Ci::Fail, Some(oid('b'))));
        let runs = cache
            .landing_runs(row.repo.clone(), oid('1'))
            .await
            .unwrap();
        assert_eq!(
            (
                runs.ci,
                runs.ci_on.clone(),
                runs.runs.iter().map(|r| r.run_id).collect::<Vec<_>>(),
                runs.oid.as_str(),
                runs.headline.as_deref(),
            ),
            (
                Ci::Fail,
                Some(oid('b')),
                vec![10],
                oid('1').as_str(),
                Some("Merge pull request from 1"),
            )
        );
    }

    /// NEX-356: GitHub has no such commit (`object(oid:)` answers
    /// `null`). It stays "not known" and is asked again after a quarter
    /// of its age at that answer, at least `RERUN_EVERY`, not in every
    /// sync; in its first hour, every sync. A later answer is stored.
    #[tokio::test]
    async fn a_commit_github_does_not_find_is_asked_less_often() {
        use crate::landed::{Ci, RERUN_EVERY, ROLLUP_SETTLE, RollupRead};
        let main = "refs/heads/main";
        let (_dir, cache) = setup("rollup-missing", vec![ev(1, "pr_merge", main, 'd')]).await;
        let mut l = landed(vec![commit(1, 'd', 0, PrLink::Pr(42), None)], &[1], vec![]);
        l.rollups.states = vec![RollupRead::missing(oid('d'))];
        cache.record_landed(l, T, T).await.unwrap();
        let due = |cache: Cache, now: i64| async move {
            cache
                .landed_work(1, now - crate::landed::REACH.as_millis() as i64, now)
                .await
                .unwrap()
                .rollup_due
        };
        assert_eq!(due(cache.clone(), T + 1).await, [oid('d')], "first hour");
        let later = T + 2 * ROLLUP_SETTLE.as_millis() as i64;
        assert_eq!(due(cache.clone(), later).await, [oid('d')]);
        let mut l = landed(vec![], &[], vec![]);
        l.rollups.states = vec![RollupRead::missing(oid('d'))];
        cache.record_landed(l, later, later).await.unwrap();
        assert_eq!(due(cache.clone(), later + 1).await, Vec::<String>::new());
        // Here a quarter of its age (2 h after landing): 30 min.
        let rerun = (RERUN_EVERY.as_millis() as i64).max((later - (T - 60_000)) / 4);
        assert!(rerun > RERUN_EVERY.as_millis() as i64);
        assert_eq!(
            due(cache.clone(), later + rerun - 1).await,
            Vec::<String>::new()
        );
        assert_eq!(due(cache.clone(), later + rerun).await, [oid('d')]);
        let feed = |cache: Cache, now: i64| async move {
            let f = cache
                .landed_feed(
                    crate::landed::Filter::default(),
                    T - 86_400_000,
                    now,
                    vec![1],
                    true,
                )
                .await
                .unwrap();
            f.rows[0].ci
        };
        assert_eq!(feed(cache.clone(), later + rerun).await, Ci::Unknown);
        // GitHub finds it later: the answer is stored and settles.
        let mut l = landed(vec![], &[], vec![]);
        l.rollups.states = vec![rollup('d', Some("SUCCESS"))];
        cache
            .record_landed(l, later + rerun, later + rerun)
            .await
            .unwrap();
        assert_eq!(feed(cache.clone(), later + rerun).await, Ci::Pass);
        assert_eq!(
            due(cache.clone(), later + rerun + 1).await,
            Vec::<String>::new()
        );
    }

    /// NEX-333: a rollup is read in every sync in the first hour after its
    /// landing, as checks start; then a pass or "no checks" is final, and
    /// a failure is read again after `RERUN_EVERY`, or a quarter of its
    /// age. A failure's names go with the read that brought them.
    #[tokio::test]
    async fn rollups_are_read_again_until_they_settle() {
        use crate::landed::{RERUN_EVERY, ROLLUP_SETTLE, RollupChecks};
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "rollups-due",
            vec![
                ev(1, "pr_merge", main, 'd'),
                ev(2, "pr_merge", main, 'e'),
                ev(3, "pr_merge", main, 'f'),
            ],
        )
        .await;
        let commits = vec![
            commit(1, 'd', 0, PrLink::Pr(42), None),
            commit(2, 'e', 0, PrLink::Pr(43), None),
            commit(3, 'f', 0, PrLink::Pr(44), None),
        ];
        let mut l = landed(commits, &[1, 2, 3], vec![]);
        l.rollups.states = vec![rollup('d', Some("FAILURE")), rollup('e', Some("SUCCESS"))];
        cache.record_landed(l, T, T).await.unwrap();
        let settle = ROLLUP_SETTLE.as_millis() as i64;
        let due = |cache: Cache, now: i64| async move {
            let w = cache
                .landed_work(1, now - crate::landed::REACH.as_millis() as i64, now)
                .await
                .unwrap();
            (w.rollup_due, w.checks_due)
        };
        // In the first hour, every one; f was never read.
        assert_eq!(
            due(cache.clone(), T).await,
            (vec![oid('d'), oid('e'), oid('f')], vec![oid('d')])
        );
        // Later, a pass read in its first hour is read once more.
        let later = T + 2 * settle;
        assert_eq!(
            due(cache.clone(), later).await.0,
            [oid('d'), oid('e'), oid('f')]
        );
        let mut l = landed(vec![], &[], vec![]);
        l.rollups.states = vec![
            rollup('d', Some("FAILURE")),
            rollup('e', Some("SUCCESS")),
            rollup('f', None),
        ];
        l.rollups.checks = vec![RollupChecks {
            oid: oid('d'),
            failed: vec![failed_check("CodSpeed")],
            push: Vec::new(),
        }];
        cache.record_landed(l, later, later).await.unwrap();
        assert_eq!(due(cache.clone(), later + 1).await, (vec![], vec![]));
        // The failure again after `RERUN_EVERY`, or a quarter of its age
        // at the read when that is longer (review of #497): here 30 min.
        let rerun = later + RERUN_EVERY.as_millis() as i64;
        assert_eq!(due(cache.clone(), rerun).await, (vec![], vec![]));
        let age = later - (T - 60_000);
        assert_eq!(
            due(cache.clone(), later + age / 4).await,
            (vec![oid('d')], vec![])
        );
        // A read drops the names it does not bring: they are read again.
        let mut l = landed(vec![], &[], vec![]);
        l.rollups.states = vec![rollup('d', Some("FAILURE"))];
        cache
            .record_landed(l, later + age / 4, later + age / 4)
            .await
            .unwrap();
        assert_eq!(
            due(cache.clone(), later + age / 4 + 1).await,
            (vec![], vec![oid('d')])
        );
    }

    /// NEX-335 (astral-sh/uv 588a741): GitHub runs push workflows only on
    /// a push's newest commit. A commit inside a push with no run of its
    /// own shows the tip's CI and names the tip; a red tip makes it red
    /// with the tip's failed workflows. A commit with runs of its own, and
    /// one inside a merge-queue merge (each has its own run there), keep
    /// their own CI.
    #[tokio::test]
    async fn a_commit_inside_a_push_shows_its_tips_ci() {
        use crate::landed::Ci;
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "inside-a-push",
            vec![
                ev(1, "pr_merge", main, 'd'),
                ev(2, "push", main, 'f'),
                ev(3, "merge_queue_merge", main, 'b'),
            ],
        )
        .await;
        let commits = vec![
            commit(1, 'd', 0, PrLink::Pr(42), None),
            commit(1, 'e', 1, PrLink::Pr(42), None),
            commit(2, 'f', 0, PrLink::None, None),
            commit(2, '1', 1, PrLink::None, None),
            commit(2, '2', 2, PrLink::None, None),
            commit(3, 'b', 0, PrLink::Pr(43), None),
            commit(3, '3', 1, PrLink::Pr(44), None),
        ];
        let runs = vec![
            run(10, 1, "CI", 'd', "success", 1),
            run(11, 1, "CI", 'f', "failure", 1),
            run(12, 1, "CI", '2', "success", 1),
            run(13, 1, "CI", 'b', "success", 1),
        ];
        let mut l = landed(commits, &[1, 2, 3], runs);
        l.push = Some(crate::landed::RunsRead {
            etag: None,
            since_ms: Some(T - 86_400_000),
        });
        l.queue = l.push.clone();
        cache.record_landed(l, T, T).await.unwrap();
        let feed = cache
            .landed_feed(
                crate::landed::Filter::default(),
                T - 86_400_000,
                T,
                vec![1],
                true,
            )
            .await
            .unwrap();
        let by = |c: char| feed.rows.iter().find(|r| r.oid == oid(c)).unwrap();
        assert_eq!(
            (by('e').ci, by('e').ci_on.clone()),
            (Ci::Pass, Some(oid('d')))
        );
        // The tip's time too: the row's TIME was blank.
        assert!(by('e').timing.took_ms.is_some());
        assert_eq!(by('e').timing, by('d').timing);
        assert_eq!(
            (by('1').ci, by('1').ci_on.clone()),
            (Ci::Fail, Some(oid('f')))
        );
        assert_eq!(by('1').failed, ["CI"]);
        assert!(by('1').red.is_empty(), "the tip's row says why it is red");
        // The window's count follows the rows: f, and 1 inside its push.
        assert_eq!(feed.failed, 2);
        assert_eq!((by('2').ci, by('2').ci_on.clone()), (Ci::Pass, None));
        assert_eq!((by('3').ci, by('3').ci_on.clone()), (Ci::NoRuns, None));
        assert_eq!((by('d').ci, by('d').ci_on.clone()), (Ci::Pass, None));
    }

    /// NEX-335 (astral-sh/uv 6d9249ab6, #23162): CI passed; a newer push
    /// cancelled "Rebase conflicted pull requests" before any job ran.
    /// GitHub's rollup counts jobs, so it said SUCCESS; ngt said
    /// "cancelled". A cancelled run's job count is read once: with none it
    /// is no result, in the row and in the landing's runs. A run cancelled
    /// with jobs stays cancelled, and the row names it. A re-run asks
    /// again.
    #[tokio::test]
    async fn a_run_cancelled_before_a_job_ran_does_not_count() {
        use crate::landed::{AttemptJobs, Ci, RunFacts};
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "cancelled-helper",
            vec![ev(1, "pr_merge", main, 'd'), ev(2, "pr_merge", main, 'e')],
        )
        .await;
        let commits = vec![
            commit(1, 'd', 0, PrLink::Pr(42), None),
            commit(2, 'e', 0, PrLink::Pr(43), None),
        ];
        let runs = vec![
            run(20, 1, "CI", 'd', "success", 1),
            run(
                21,
                2,
                "Rebase conflicted pull requests",
                'd',
                "cancelled",
                1,
            ),
            run(22, 1, "CI", 'e', "cancelled", 1),
            run(23, 2, "Rebase conflicted pull requests", 'e', "success", 1),
        ];
        let mut l = landed(commits, &[1, 2], runs);
        // GitHub lists no check for a run with no job: its rollup passed.
        l.rollups.states[0].state = Some("SUCCESS".into());
        cache.record_landed(l, T, T).await.unwrap();
        let rows = |cache: Cache| async move {
            cache
                .landed_feed(
                    crate::landed::Filter::default(),
                    T - 86_400_000,
                    T,
                    vec![1],
                    true,
                )
                .await
                .unwrap()
                .rows
        };
        let ci = |rows: &[crate::landed::LandedRow], c: char| {
            let r = rows.iter().find(|r| r.oid == oid(c)).unwrap();
            (r.ci, r.cancelled.clone())
        };
        let before = rows(cache.clone()).await;
        assert_eq!(
            ci(&before, 'd'),
            (
                Ci::Cancelled,
                vec!["Rebase conflicted pull requests".to_owned()]
            )
        );
        let due = |cache: Cache| async move {
            cache
                .landed_work(1, T - crate::landed::REACH.as_millis() as i64, T)
                .await
                .unwrap()
                .jobs_due
        };
        assert_eq!(due(cache.clone()).await, [(22, 1), (21, 1)]);
        let mut read = landed(vec![], &[], vec![]);
        read.run_facts = RunFacts {
            earlier: vec![],
            jobs: vec![
                AttemptJobs {
                    run_id: 21,
                    attempt: 1,
                    jobs: 0,
                },
                AttemptJobs {
                    run_id: 22,
                    attempt: 1,
                    jobs: 132,
                },
            ],
        };
        cache.record_landed(read, T + 1, T + 1).await.unwrap();
        assert!(due(cache.clone()).await.is_empty(), "each is read once");
        let after = rows(cache.clone()).await;
        assert_eq!(ci(&after, 'd'), (Ci::Pass, vec![]));
        assert_eq!(ci(&after, 'e'), (Ci::Cancelled, vec!["CI".to_owned()]));
        let repo = after[0].repo.clone();
        let runs = cache.landing_runs(repo, oid('d')).await.unwrap();
        assert_eq!(runs.ci, Ci::Pass);
        assert_eq!(
            runs.runs.iter().map(|r| r.run_id).collect::<Vec<_>>(),
            [20],
            "GitHub lists no check for it"
        );
        // A re-run of it is a new attempt: its count is not known.
        cache
            .record_landed(
                landed(
                    vec![],
                    &[],
                    vec![run(
                        21,
                        2,
                        "Rebase conflicted pull requests",
                        'd',
                        "cancelled",
                        2,
                    )],
                ),
                T + 2,
                T + 2,
            )
            .await
            .unwrap();
        assert_eq!(due(cache.clone()).await, [(21, 2)]);
    }

    /// A landed row names its PR by the merged read's title and author,
    /// or by the stored PR (with its size); a direct push and a force
    /// push say "no PR"; a run that ngt saw fail and then pass on the
    /// same commit passed on retry; CI time comes from the runs.
    #[tokio::test]
    async fn a_landed_row_names_its_pr_and_how_its_ci_went() {
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "flow-landed",
            vec![
                ev(1, "pr_merge", main, 'd'),
                ev(2, "push", main, 'e'),
                ev(3, "force_push", main, 'f'),
                ev(4, "pr_merge", main, 'b'),
            ],
        )
        .await;
        let commits = vec![
            commit(1, 'd', 0, PrLink::Pr(42), Some("Fix the race")),
            commit(2, 'e', 0, PrLink::None, None),
            commit(3, 'f', 0, PrLink::Pr(44), Some("Forced")),
            commit(4, 'b', 0, PrLink::Pr(43), None),
        ];
        // First read: attempt 1 of "Tests" failed; "Lint" is a re-run
        // whose failed attempt ngt never saw.
        let first = vec![
            run(9, 1, "Tests", 'd', "failure", 1),
            run(10, 2, "Lint", 'd', "success", 2),
        ];
        cache
            .record_landed(landed(commits, &[1, 2, 3, 4], first), T, T)
            .await
            .unwrap();
        let rows = |cache: Cache| async move {
            let filter = crate::landed::Filter {
                limit: crate::landed::FEED_LIMIT,
                repo: None,
                since: crate::events::Since::Ago(crate::landed::REACH),
            };
            cache
                .landed_feed(filter, T - 86_400_000, T, vec![1], true)
                .await
                .unwrap()
                .rows
        };
        let before = rows(cache.clone()).await;
        let first = before.iter().find(|r| r.oid == oid('d')).unwrap();
        assert!(first.passed_on_retry.is_empty(), "no retry seen yet");
        assert_eq!(first.timing.queued_ms, Some(60_000), "attempt 1 waited");
        // The re-run of "Tests" passes on the same commit, and the sync
        // that reads it reads the rollup again (NEX-333).
        let mut rerun = landed(vec![], &[], vec![run(9, 1, "Tests", 'd', "success", 2)]);
        rerun.rollups.states = vec![RollupRead {
            oid: oid('d'),
            state: Some("SUCCESS".into()),
            found: true,
        }];
        cache.record_landed(rerun, T + 1, T + 1).await.unwrap();
        let got = rows(cache.clone()).await;
        let by = |c: char| got.iter().find(|r| r.oid == oid(c)).unwrap();
        let merged = by('d');
        assert_eq!(
            merged.pr_facts,
            Some(PrFacts {
                title: "Fix the race".into(),
                author_login: Some("sam".into()),
                author_kind: ngt_proto::AuthorKind::User,
            })
        );
        assert_eq!(
            merged.passed_on_retry,
            ["Tests"],
            "only with a failed attempt seen"
        );
        assert_eq!(merged.ci, crate::landed::Ci::Pass);
        assert_eq!(merged.timing.took_ms, Some(10 * 60_000));
        // NEX-384: the journey's "CI on the default branch" is when the
        // last run ended.
        assert_eq!(merged.timing.ended_at_ms, Some(T - 40 * 60_000));
        assert_eq!(
            merged.timing.queued_ms, None,
            "a re-run's start is not a wait"
        );
        assert!(!merged.no_pr());
        // A row stored without facts takes the stored PR's title and size.
        let stored = by('b');
        assert_eq!(
            stored.pr_facts.as_ref().map(|f| f.title.as_str()),
            Some("Stored title")
        );
        assert_eq!(stored.size, Some(SIZE));
        assert_eq!(
            merged.size, None,
            "PR #42 is not in the cache, and the landed sync read no size"
        );
        assert!(by('e').no_pr(), "a direct push");
        assert_eq!(by('e').pr_facts, None);
        assert!(by('f').no_pr(), "a force push");
    }

    /// A merged PR's size from the landed sync goes on each of
    /// its commits and wins over a stored PR's. It stays when a commit is
    /// stored again with the same PR, and goes with a new PR. A size read
    /// with no answer is read, but not known.
    #[tokio::test]
    async fn a_landed_prs_size_stays_with_its_pr() {
        use crate::landed::PrSize;
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "landed-pr-size",
            vec![ev(1, "pr_merge", main, 'd'), ev(2, "pr_merge", main, 'b')],
        )
        .await;
        let read = crate::cache::Size {
            additions: 8,
            deletions: 5,
            changed_files: 2,
        };
        let commits = || {
            vec![
                commit(1, 'd', 0, PrLink::Pr(42), Some("Fix the race")),
                commit(1, '8', 1, PrLink::Pr(42), Some("Fix the race")),
                commit(2, 'b', 0, PrLink::Pr(43), None),
            ]
        };
        let no_size = || async {
            cache
                .landed_work(1, T - 86_400_000, T)
                .await
                .unwrap()
                .no_size
        };
        cache
            .record_landed(landed(commits(), &[1, 2], vec![]), T, T)
            .await
            .unwrap();
        assert_eq!(no_size().await, [42, 43], "newest landing first");
        let mut sized = landed(commits(), &[], vec![]);
        sized.sizes = vec![
            PrSize {
                number: 42,
                size: Some(read),
            },
            PrSize {
                number: 43,
                size: Some(read),
            },
        ];
        cache.record_landed(sized, T, T).await.unwrap();
        let sizes = || async {
            let filter = crate::landed::Filter {
                limit: crate::landed::FEED_LIMIT,
                repo: None,
                since: crate::events::Since::Ago(crate::landed::REACH),
            };
            let feed = cache
                .landed_feed(filter, T - 86_400_000, T, vec![1], true)
                .await
                .unwrap();
            let mut rows: Vec<(char, Option<crate::cache::Size>)> = feed
                .rows
                .iter()
                .map(|r| (r.oid.chars().next().unwrap(), r.size))
                .collect();
            rows.sort_by_key(|r| r.0);
            rows
        };
        assert_eq!(
            sizes().await,
            [('8', Some(read)), ('b', Some(read)), ('d', Some(read))],
            "#43's read size wins over its stored one"
        );
        assert!(no_size().await.is_empty());

        let mut moved = commits();
        moved[0].pr = PrLink::Pr(44);
        cache
            .record_landed(landed(moved, &[], vec![]), T, T)
            .await
            .unwrap();
        assert_eq!(
            sizes().await,
            [('8', Some(read)), ('b', Some(read)), ('d', None)]
        );
        assert_eq!(no_size().await, [44]);
        let mut none = landed(vec![], &[], vec![]);
        none.sizes = vec![PrSize {
            number: 44,
            size: None,
        }];
        cache.record_landed(none, T, T).await.unwrap();
        assert_eq!(sizes().await[2], ('d', None));
        assert!(no_size().await.is_empty(), "asked once");
        // A later "no size" for a PR that has one keeps it (review of
        // #423): the host said it once, and a merged PR's size stays.
        let mut late = landed(vec![], &[], vec![]);
        late.sizes = vec![PrSize {
            number: 42,
            size: None,
        }];
        cache.record_landed(late, T, T).await.unwrap();
        assert_eq!(sizes().await[..2], [('8', Some(read)), ('b', Some(read))]);
    }

    /// An event links to its PR: a landing by the landed sync's PR, with
    /// its commit count; a branch push by the one PR whose head or
    /// commits hold its `after`. A direct push the host links to no PR is
    /// never linked by commit, and a force push has no count.
    #[tokio::test]
    async fn an_event_links_to_its_pr() {
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "flow-activity",
            vec![
                ev(1, "pr_merge", main, 'd'),
                ev(2, "push", main, 'a'),
                ev(3, "force_push", main, 'f'),
                ev(4, "push", "refs/heads/feature", 'a'),
                ev(5, "push", "refs/heads/feature", 'c'),
                ev(6, "push", "refs/heads/other", '9'),
            ],
        )
        .await;
        let commits = vec![
            commit(1, 'd', 0, PrLink::Pr(42), Some("Fix the race")),
            commit(1, '8', 1, PrLink::Pr(42), Some("Fix the race")),
            commit(2, 'a', 0, PrLink::None, None),
            commit(3, 'f', 0, PrLink::Pr(44), Some("Forced")),
        ];
        cache
            .record_landed(landed(commits, &[1, 2, 3], vec![]), T, T)
            .await
            .unwrap();
        let filter = crate::events::Filter {
            limit: crate::events::FEED_LIMIT,
            repo: None,
            actor: None,
            kinds: vec![],
            since: crate::events::Since::Ago(crate::landed::REACH),
        };
        let window = read::Window {
            since_ms: Some(T - 86_400_000),
            after: None,
            marks: Default::default(),
            now_ms: 0,
        };
        let feed = cache
            .event_feed(filter.clone(), window, vec![1])
            .await
            .unwrap();
        let links: Vec<(String, Option<u64>, Option<u64>)> = feed
            .rows
            .iter()
            .map(|r| (r.event.key.clone(), r.pr, r.commits))
            .collect();
        let want = vec![
            ("activity:1".to_owned(), Some(42), Some(2)),
            ("activity:2".to_owned(), None, Some(1)),
            ("activity:3".to_owned(), Some(44), None),
            ("activity:4".to_owned(), Some(5), None),
            ("activity:5".to_owned(), Some(5), None),
            ("activity:6".to_owned(), None, None),
        ];
        assert_eq!(links, want);
        // The agent page reads the same links.
        let page = cache
            .event_page(filter, None, None, vec![1], 50)
            .await
            .unwrap();
        let mut paged: Vec<_> = page
            .rows
            .iter()
            .map(|r| (r.event.key.clone(), r.pr, r.commits))
            .collect();
        paged.sort();
        assert_eq!(paged, want);
    }

    /// NEX-281: a push whose commit no stored PR holds (a force push
    /// rewrote it) links to the stored PR of its branch in its repo, when
    /// exactly one PR was open on the branch at the push: opened at or
    /// before it, and open when read at or after it, or merged or closed
    /// at or after it. A row read open before the push may have ended
    /// since: it blocks the link (review of #447). The merge
    /// time comes from the merged PRs of the landed sync or from the PR's
    /// detail. A wrong link is worse than none, so none for: a PR opened
    /// after the push, one merged before it (a later comment moves
    /// `updatedAt`), two PRs that fit, one whose end is not known, the
    /// default branch, a landing, another repo's branch, a merge event.
    #[tokio::test]
    async fn a_push_links_to_the_pr_of_its_branch() {
        use crate::xray::path::{Facts, MergedPr, OwnersFile, PathKind, Slice};
        let (_dir, cache) = setup(
            "flow-branch-pr",
            vec![
                ev(1, "force_push", "refs/heads/fix", 'e'),
                ev(2, "push", "refs/heads/open", 'e'),
                ev(3, "force_push", "refs/heads/commented", 'e'),
                ev(4, "force_push", "refs/heads/two", 'e'),
                ev(5, "force_push", "refs/heads/unknown", 'e'),
                ev(6, "force_push", "refs/heads/main", 'e'),
                ev(7, "push", "refs/heads/landed", 'e'),
                ev(8, "force_push", "refs/heads/elsewhere", 'e'),
                ev(9, "force_push", "refs/heads/shut", 'e'),
                ev(10, "pr_merge", "refs/heads/open", 'e'),
                ev(11, "force_push", "refs/heads/later", 'e'),
                ev(12, "force_push", "refs/heads/reuse", 'e'),
                ev(13, "force_push", "refs/heads/stale", 'e'),
            ],
        )
        .await;
        const H: i64 = 3_600_000;
        const D: i64 = 24 * H;
        let on = |repo: u64, number: u64, branch: &str, state: PrState, created: i64| {
            let mut p = with_ci(pr(repo, number, "Branch", T), None, None);
            p.state = state;
            p.created_at_ms = created;
            let d = p.details.as_mut().unwrap();
            d.head_ref = Some(branch.into());
            d.head_sha = Some(oid('f'));
            p
        };
        let prs = vec![
            // The audit's case: merged an hour after the force push; a PR
            // opened on the branch after the push is not its PR.
            on(1, 60, "fix", PrState::Merged, T - 10 * D),
            on(1, 61, "fix", PrState::Open, T + 2 * H),
            on(1, 62, "open", PrState::Open, T - D),
            // Merged five days before the push, commented on since.
            on(1, 63, "commented", PrState::Merged, T - 10 * D),
            on(1, 65, "two", PrState::Merged, T - 10 * D),
            on(1, 66, "two", PrState::Open, T - D),
            // Merged, updated after the push, no merge time stored.
            on(1, 67, "unknown", PrState::Merged, T - 10 * D),
            // A deploy PR from the default branch.
            on(1, 68, "main", PrState::Open, T - D),
            on(1, 69, "landed", PrState::Open, T - D),
            on(2, 70, "elsewhere", PrState::Open, T - D),
            on(1, 71, "shut", PrState::Closed, T - 10 * D),
            on(1, 72, "later", PrState::Merged, T - 10 * D),
            // Stored as open, last read five days before the push: it can
            // have merged since. A PR opened after the push is not its PR.
            {
                let mut p = on(1, 80, "reuse", PrState::Open, T - 10 * D);
                p.updated_at_ms = T - 5 * D;
                p
            },
            on(1, 81, "reuse", PrState::Open, T + 2 * H),
            // A row read open before the push blocks a PR that fits.
            {
                let mut p = on(1, 82, "stale", PrState::Open, T - 10 * D);
                p.updated_at_ms = T - 5 * D;
                p
            },
            on(1, 83, "stale", PrState::Merged, T - 10 * D),
        ];
        cache
            .record_section_fetch(fetch("branches", T - 1, true, prs.clone()))
            .await
            .unwrap();
        // Merge and close times from the PR's detail.
        for (number, merged, closed) in [
            (63, Some(T - 5 * D), Some(T - 5 * D)),
            (71, None, Some(T + H)),
            (72, Some(T + H), Some(T + H)),
        ] {
            let mut d = detail(vec![], vec![]);
            d.pr = prs.iter().find(|p| p.number == number).unwrap().clone();
            d.life = Some(crate::life::Life {
                merged_at_ms: merged,
                closed_at_ms: closed,
                reviews: vec![],
                reviews_total: 0,
                journey: None,
            });
            cache.record_pr_detail(T, d).await.unwrap();
        }
        // Merge times from the landed sync's merged PRs.
        let facts = Facts {
            repo: write::RepoRecord {
                db_id: 1,
                node_id: "R_1".into(),
                full_name: "org/repo1".into(),
                is_private: false,
            },
            branch: Some("main".into()),
            kind: PathKind::File,
            owners: OwnersFile::None,
            owner_errors: None,
        };
        cache
            .record_path_facts("a.rs".into(), facts, T)
            .await
            .unwrap();
        let merged = |number: u64| MergedPr {
            number,
            title: "Branch".into(),
            author: Some("lena".into()),
            author_kind: ngt_proto::AuthorKind::User,
            merged_at_ms: T + H,
            merge_oid: None,
            files: vec![],
            files_total: 0,
            reviews: vec![],
            reviews_total: 0,
        };
        let slice = Slice {
            branch: "main".into(),
            from_ms: T - 30 * D,
            to_ms: T + 2 * H,
            prs: vec![merged(60), merged(65), merged(83)],
            fetched_at_ms: T + 2 * H,
        };
        assert!(cache.record_merged_slice(1, slice).await.unwrap());
        // The default branch, and event 7 as a landing with no commit
        // mapped.
        cache
            .record_landed(landed(vec![], &[7], vec![]), T, T)
            .await
            .unwrap();
        let filter = crate::events::Filter {
            limit: crate::events::FEED_LIMIT,
            repo: None,
            actor: None,
            kinds: vec![],
            since: crate::events::Since::Ago(crate::landed::REACH),
        };
        let window = read::Window {
            since_ms: Some(T - 86_400_000),
            after: None,
            marks: Default::default(),
            now_ms: 0,
        };
        let feed = cache
            .event_feed(filter.clone(), window, vec![1])
            .await
            .unwrap();
        let links: Vec<(String, Option<u64>)> = feed
            .rows
            .iter()
            .map(|r| (r.event.key.clone(), r.pr))
            .collect();
        let want = vec![
            ("activity:1".to_owned(), Some(60)),
            ("activity:2".to_owned(), Some(62)),
            ("activity:3".to_owned(), None),
            ("activity:4".to_owned(), None),
            ("activity:5".to_owned(), None),
            ("activity:6".to_owned(), None),
            ("activity:7".to_owned(), None),
            ("activity:8".to_owned(), None),
            ("activity:9".to_owned(), Some(71)),
            ("activity:10".to_owned(), None),
            ("activity:11".to_owned(), Some(72)),
            ("activity:12".to_owned(), None),
            ("activity:13".to_owned(), None),
        ];
        assert_eq!(links, want);
        // The agent page reads the same links.
        let page = cache
            .event_page(filter, None, None, vec![1], 50)
            .await
            .unwrap();
        let mut paged: Vec<_> = page
            .rows
            .iter()
            .map(|r| (r.event.key.clone(), r.pr))
            .collect();
        paged.sort();
        let mut want = want;
        want.sort();
        assert_eq!(paged, want);

        // #661: PR #62's state was read alone (merged), with no end time.
        // It was still open at its `updatedAt`, after the push: the link
        // stays. #80 was last read open before the push: none, as before.
        for number in [62, 80] {
            let node = pr(1, number, "", 0).node_id;
            let state = (node.clone(), PrState::Merged);
            let changed = cache
                .record_left_states(vec![(node, T + D)], vec![state], T + H)
                .await
                .unwrap();
            assert_eq!(changed, 1);
        }
        let feed = cache
            .event_feed(
                crate::events::Filter {
                    limit: crate::events::FEED_LIMIT,
                    repo: None,
                    actor: None,
                    kinds: vec![],
                    since: crate::events::Since::Ago(crate::landed::REACH),
                },
                read::Window {
                    since_ms: Some(T - 86_400_000),
                    after: None,
                    marks: Default::default(),
                    now_ms: 0,
                },
                vec![1],
            )
            .await
            .unwrap();
        let mut after: Vec<_> = feed
            .rows
            .iter()
            .map(|r| (r.event.key.clone(), r.pr))
            .collect();
        after.sort();
        assert_eq!(after, want);
    }

    /// NEX-281 review: the branch read searches `pr_head_ref`, not every
    /// PR of the repo for each branch (5,000 PRs and 500 branches took
    /// about 1 s).
    #[tokio::test]
    async fn the_branch_read_searches_by_head_branch() {
        let (_dir, cache) = setup("flow-branch-plan", vec![]).await;
        let plan = cache
            .read(|conn| {
                let mut stmt = conn
                    .prepare(&format!("EXPLAIN QUERY PLAN {}", read::BRANCH_PRS_SQL))
                    .unwrap();
                Ok(stmt
                    .query_map(["[[1,\"fix\"]]"], |r| r.get::<_, String>(3))
                    .unwrap()
                    .map(Result::unwrap)
                    .collect::<Vec<_>>())
            })
            .await
            .unwrap();
        assert!(
            plan.iter()
                .any(|l| l == "SEARCH p USING INDEX pr_head_ref (repo_db_id=? AND head_ref=?)"),
            "{plan:?}"
        );
    }

    /// The keys of repo 1's pushes whose PR is to be read at `now`.
    async fn due(cache: &Cache, now: i64, limit: usize) -> Vec<String> {
        let (_, pushes) = cache
            .pushes_to_read(1, T - 86_400_000, now, limit)
            .await
            .unwrap();
        pushes.into_iter().map(|p| p.event_key).collect()
    }

    /// Founder report 2026-11-06 ("Activity rows still show `?`"): the
    /// events sync reads the PR of each push to a branch, newest first,
    /// at most `limit`; a landing, a tag and a push read with a PR are
    /// not asked. A push read with no PR is asked again after an hour
    /// while it is younger than a day. A read links the push and gives
    /// the PR's size at its head. An older push of the PR shows the newest
    /// size read after it, as later. A new push shows none until it is
    /// read. A landing shows its merged PR's size from the landed sync.
    #[tokio::test]
    async fn a_pushs_pr_read_gives_its_size_at_its_head_or_later() {
        use crate::events::{PrRead, PushPr};
        use crate::landed::PrSize;
        let main = "refs/heads/main";
        let feature = "refs/heads/feature";
        let (_dir, cache) = setup(
            "push-pr-reads",
            vec![
                ev(1, "pr_merge", main, 'd'),
                ev(2, "push", feature, 'e'),
                ev(3, "push", feature, 'b'),
                ev(4, "force_push", "refs/heads/solo", 'f'),
                ev(5, "push", main, '9'),
                ev(6, "push", "refs/tags/v1", '8'),
                ev(8, "push", "refs/heads/stored", '5'),
            ],
        )
        .await;
        // #43, stored at head `7` with its size after ngt stored the
        // pushes (at T), holds `5`: its push shows that size as later.
        let mut d = detail(vec![], vec![]);
        d.pr = with_shape(
            with_ci(pr(1, 43, "Stored title", 10), Some(CiState::Success), None),
            Some(Some(SIZE)),
            None,
        );
        d.pr.details.as_mut().unwrap().head_sha = Some(oid('7'));
        d.commits = Some(PrCommits {
            messages: vec![CommitMessage {
                oid: oid('5'),
                message: "Stored".into(),
            }],
            total: 1,
        });
        cache.record_pr_detail(T + 1, d).await.unwrap();
        cache
            .record_landed(
                landed(
                    vec![
                        commit(1, 'd', 0, PrLink::Pr(42), None),
                        commit(5, '9', 0, PrLink::None, None),
                    ],
                    &[1, 5],
                    vec![],
                ),
                T,
                T,
            )
            .await
            .unwrap();
        let keys =
            |ids: &[u64]| -> Vec<String> { ids.iter().map(|i| format!("activity:{i}")).collect() };
        assert_eq!(
            due(&cache, T, 10).await,
            keys(&[2, 3, 4, 8]),
            "newest first"
        );
        assert_eq!(due(&cache, T, 2).await, keys(&[2, 3]), "the cap");
        let size = |additions| crate::cache::Size {
            additions,
            deletions: 3,
            changed_files: 2,
        };
        let read = |id: u64, head: char, additions| PushPr {
            event_key: format!("activity:{id}"),
            pr: Some(PrRead {
                number: 60,
                head_oid: oid(head),
                size: Some(size(additions)),
            }),
        };
        // Read 30 s after ngt stored the pushes, at T.
        let at = T + 30_000;
        let reads = vec![
            read(2, 'e', 12),
            read(3, 'e', 12),
            PushPr {
                event_key: "activity:4".into(),
                pr: None,
            },
        ];
        assert_eq!(
            cache
                .record_push_prs(1, reads, vec![], vec![], at)
                .await
                .unwrap(),
            2,
            "a read with no PR shows nothing new"
        );
        assert_eq!(due(&cache, at, 10).await, keys(&[8]), "read once");
        assert_eq!(
            due(&cache, at + 3_600_001, 10).await,
            keys(&[8, 4]),
            "no PR: asked again after an hour, after the pushes never read"
        );
        assert_eq!(
            due(&cache, T + 86_400_000, 10).await,
            keys(&[8]),
            "no PR: not past a day"
        );

        let rows = || async {
            let filter = crate::events::Filter::default();
            let window = read::Window {
                since_ms: Some(T - 86_400_000),
                after: None,
                marks: Default::default(),
                now_ms: 0,
            };
            let feed = cache
                .event_feed(filter.clone(), window, vec![1])
                .await
                .unwrap();
            let page = cache
                .event_page(filter, None, None, vec![1], 50)
                .await
                .unwrap();
            let of = |rows: &[crate::events::FeedRow]| {
                let mut out: Vec<_> = rows
                    .iter()
                    .map(|r| (r.event.key.clone(), r.pr, r.pr_size, r.pr_size_later))
                    .collect();
                out.sort_by(|a, b| a.0.cmp(&b.0));
                out
            };
            assert_eq!(of(&feed.rows), of(&page.rows), "the agent page agrees");
            of(&feed.rows)
        };
        let row = |rows: &[(String, Option<u64>, Option<crate::cache::Size>, bool)], id: u64| {
            let key = format!("activity:{id}");
            let r = rows.iter().find(|r| r.0 == key).unwrap();
            (r.1, r.2, r.3)
        };
        let now = rows().await;
        assert_eq!(
            row(&now, 2),
            (Some(60), Some(size(12)), false),
            "at its head"
        );
        assert_eq!(row(&now, 3), (Some(60), Some(size(12)), true), "later");
        assert_eq!(row(&now, 4), (None, None, false), "no PR");
        assert_eq!(row(&now, 1), (Some(42), None, false), "not read yet");
        assert_eq!(
            row(&now, 8),
            (Some(43), Some(SIZE), true),
            "the PR list's size, read after the push"
        );

        // A merged PR's size from the landed sync; a new push on the PR.
        let mut sized = landed(vec![], &[], vec![]);
        sized.sizes = vec![PrSize {
            number: 42,
            size: Some(size(120)),
        }];
        cache.record_landed(sized, T, T).await.unwrap();
        cache
            .record_repo_events(
                RepoEvents {
                    repo_db_id: 1,
                    events: vec![EventRecord {
                        occurred_at_ms: T,
                        ..ev(7, "push", feature, '6')
                    }],
                    etag: None,
                    complete_since_ms: None,
                    not_modified: false,
                    older_cursor: None,
                },
                at + 1,
                at + 1,
            )
            .await
            .unwrap();
        let moved = rows().await;
        assert_eq!(row(&moved, 1), (Some(42), Some(size(120)), false), "merged");
        assert_eq!(row(&moved, 7), (None, None, false), "not read yet");
        assert_eq!(due(&cache, at + 2, 10).await, keys(&[7, 8]));
        cache
            .record_push_prs(1, vec![read(7, '6', 20)], vec![], vec![], at + 2)
            .await
            .unwrap();
        let read_again = rows().await;
        assert_eq!(row(&read_again, 7), (Some(60), Some(size(20)), false));
        assert_eq!(
            row(&read_again, 2),
            (Some(60), Some(size(12)), false),
            "its own head's size stays"
        );
        assert_eq!(
            row(&read_again, 3),
            (Some(60), Some(size(20)), true),
            "the newest"
        );
    }

    fn no_pr(id: u64) -> crate::events::PushPr {
        crate::events::PushPr {
            event_key: format!("activity:{id}"),
            pr: None,
        }
    }

    fn pr_read(id: u64, number: u64, head: char) -> crate::events::PushPr {
        crate::events::PushPr {
            event_key: format!("activity:{id}"),
            pr: Some(crate::events::PrRead {
                number,
                head_oid: oid(head),
                size: Some(SIZE),
            }),
        }
    }

    fn keys(ids: &[u64]) -> Vec<String> {
        ids.iter().map(|i| format!("activity:{i}")).collect()
    }

    const HOUR: i64 = 3_600_000;

    /// Review of #430: pushes read with no PR are read again together,
    /// once an hour per repo, not each an hour after its own read. A read
    /// that finds what the last one found changes no row. A merge queue's
    /// ref has no PR of its own and is never read.
    #[tokio::test]
    async fn no_pr_pushes_are_read_again_together_once_an_hour() {
        let (_dir, cache) = setup(
            "push-pr-hourly",
            vec![
                ev(1, "push", "refs/heads/a", '1'),
                ev(2, "push", "refs/heads/b", '2'),
                ev(3, "push", "refs/heads/gh-readonly-queue/main/pr-5-abc", '3'),
            ],
        )
        .await;
        assert_eq!(due(&cache, T, 10).await, keys(&[1, 2]), "not the queue");
        let half = HOUR / 2;
        assert_eq!(
            cache
                .record_push_prs(1, vec![no_pr(1)], vec![], vec![], T)
                .await
                .unwrap(),
            0,
            "no PR shows nothing new"
        );
        cache
            .record_push_prs(1, vec![no_pr(2)], vec![], vec![], T + half)
            .await
            .unwrap();
        assert!(due(&cache, T + HOUR - 1, 10).await.is_empty());
        assert_eq!(
            due(&cache, T + HOUR, 10).await,
            keys(&[1, 2]),
            "both, when the oldest is due"
        );
        assert_eq!(
            cache
                .record_push_prs(1, vec![no_pr(1), no_pr(2)], vec![], vec![], T + HOUR)
                .await
                .unwrap(),
            0,
            "the same answer again changes nothing"
        );
        assert!(due(&cache, T + 2 * HOUR - 1, 10).await.is_empty());
        assert_eq!(due(&cache, T + 2 * HOUR, 10).await, keys(&[1, 2]));
    }

    /// Review of #430: a push whose read failed is read again after an
    /// hour, then after 6 hours, then never. Other pushes are not held.
    #[tokio::test]
    async fn a_failed_push_read_backs_off_then_stops() {
        let (_dir, cache) = setup(
            "push-pr-backoff",
            vec![
                ev(1, "push", "refs/heads/a", '1'),
                ev(2, "push", "refs/heads/b", '2'),
            ],
        )
        .await;
        let fail = |at: i64| {
            let cache = cache.clone();
            async move {
                cache
                    .record_push_prs(1, vec![], keys(&[1]), vec![], at)
                    .await
                    .unwrap()
            }
        };
        assert_eq!(
            cache
                .record_push_prs(1, vec![pr_read(2, 9, '2')], keys(&[1]), vec![], T)
                .await
                .unwrap(),
            1
        );
        assert!(due(&cache, T + HOUR - 1, 10).await.is_empty());
        assert_eq!(due(&cache, T + HOUR, 10).await, keys(&[1]));
        assert_eq!(fail(T + HOUR).await, 0, "a failure shows nothing new");
        assert!(due(&cache, T + 7 * HOUR - 1, 10).await.is_empty());
        assert_eq!(due(&cache, T + 7 * HOUR, 10).await, keys(&[1]));
        fail(T + 7 * HOUR).await;
        assert!(
            due(&cache, T + 20 * 24 * HOUR, 10).await.is_empty(),
            "never after the third"
        );
    }

    /// Second review of #430: a push held for others' failure takes no
    /// strike. An outage over three syncs (T, T+1h, T+7h) leaves the
    /// push due an hour after each, never stopped. A read after it
    /// clears the hold.
    #[tokio::test]
    async fn an_outage_holds_pushes_with_no_strike() {
        let (_dir, cache) = setup("push-pr-held", vec![ev(1, "push", "refs/heads/a", '1')]).await;
        for at in [T, T + HOUR, T + 7 * HOUR] {
            assert_eq!(
                cache
                    .record_push_prs(1, vec![], vec![], keys(&[1]), at)
                    .await
                    .unwrap(),
                0,
                "a hold shows nothing new"
            );
            assert!(due(&cache, at + HOUR - 1, 10).await.is_empty());
            assert_eq!(due(&cache, at + HOUR, 10).await, keys(&[1]), "held an hour");
        }
        cache
            .record_push_prs(1, vec![pr_read(1, 9, '1')], vec![], vec![], T + 8 * HOUR)
            .await
            .unwrap();
        assert!(due(&cache, T + 20 * HOUR, 10).await.is_empty(), "read");
    }

    /// Second review of #430: a hold and the strikes wait apart. Push 1,
    /// held, then failing alone, has 1 strike: due again an hour later,
    /// not 6. Push 2 has 2 strikes whose 6 hours are over: a hold makes
    /// it due an hour later, not 6 hours later, and its third failure
    /// stops it.
    #[tokio::test]
    async fn a_hold_keeps_a_pushs_strikes_as_they_are() {
        let (_dir, cache) = setup(
            "push-pr-held-strikes",
            vec![
                ev(1, "push", "refs/heads/a", '1'),
                ev(2, "push", "refs/heads/b", '2'),
            ],
        )
        .await;
        let record = |failed: &[u64], held: &[u64], at: i64| {
            let (cache, failed, held) = (cache.clone(), keys(failed), keys(held));
            async move {
                cache
                    .record_push_prs(1, vec![], failed, held, at)
                    .await
                    .unwrap()
            }
        };
        let has = |due: Vec<String>, id: u64| due.contains(&format!("activity:{id}"));
        record(&[2], &[], T - 13 * HOUR).await;
        record(&[2], &[], T - 12 * HOUR).await;
        record(&[], &[1, 2], T).await;
        assert!(due(&cache, T + HOUR - 1, 10).await.is_empty());
        let after_hold = due(&cache, T + HOUR, 10).await;
        assert!(has(after_hold.clone(), 1), "{after_hold:?}");
        assert!(has(after_hold.clone(), 2), "an hour, not 6: {after_hold:?}");

        record(&[1, 2], &[], T + HOUR).await;
        assert!(!has(due(&cache, T + 2 * HOUR - 1, 10).await, 1));
        assert!(has(due(&cache, T + 2 * HOUR, 10).await, 1), "1 strike");
        assert!(
            !has(due(&cache, T + 30 * 24 * HOUR, 10).await, 2),
            "the third strike stops 2"
        );
    }

    /// Second review of #430: a PR first found on a branch is new
    /// evidence. The earlier pushes on that branch whose reads failed are
    /// read again, also at "never" or held: one read before with no PR,
    /// one never read. Another branch's are not.
    #[tokio::test]
    async fn a_pr_found_on_a_branch_revives_its_failed_pushes() {
        let (_dir, cache) = setup(
            "push-pr-revive",
            vec![
                ev(1, "push", "refs/heads/f", '1'),
                ev(2, "push", "refs/heads/f", '2'),
                ev(3, "push", "refs/heads/f", '3'),
                ev(4, "push", "refs/heads/g", '4'),
            ],
        )
        .await;
        cache
            .record_push_prs(1, vec![no_pr(2)], vec![], vec![], T)
            .await
            .unwrap();
        for at in [T, T + HOUR, T + 7 * HOUR] {
            cache
                .record_push_prs(1, vec![], keys(&[2, 3, 4]), vec![], at)
                .await
                .unwrap();
        }
        let later = T + 2 * 24 * HOUR;
        assert_eq!(due(&cache, later, 10).await, keys(&[1]), "2, 3, 4: never");
        // 2 is also held: the PR found lifts the hold too.
        cache
            .record_push_prs(1, vec![], vec![], keys(&[2]), later - 1)
            .await
            .unwrap();
        cache
            .record_push_prs(1, vec![pr_read(1, 9, '1')], vec![], vec![], later)
            .await
            .unwrap();
        assert_eq!(
            due(&cache, later, 10).await,
            keys(&[3, 2]),
            "never read first, then read; 4 is on another branch"
        );
    }

    /// Review of #430: the first read that finds a PR on a branch marks
    /// the earlier pushes on that branch read with no PR as due, also
    /// past a day: the PR was opened after them. Another branch's pushes
    /// are not marked, and a later read of the same PR marks none again.
    #[tokio::test]
    async fn a_pr_found_on_a_branch_marks_its_earlier_no_pr_pushes_due() {
        let (_dir, cache) = setup(
            "push-pr-branch",
            vec![
                ev(1, "push", "refs/heads/f", '1'),
                ev(2, "push", "refs/heads/f", '2'),
                ev(3, "push", "refs/heads/f", '3'),
                ev(4, "push", "refs/heads/g", '4'),
            ],
        )
        .await;
        cache
            .record_push_prs(1, vec![no_pr(3), no_pr(4)], vec![], vec![], T)
            .await
            .unwrap();
        let later = T + 2 * 24 * HOUR;
        assert_eq!(due(&cache, later, 10).await, keys(&[1, 2]));
        cache
            .record_push_prs(1, vec![pr_read(2, 9, '2')], vec![], vec![], later)
            .await
            .unwrap();
        assert_eq!(due(&cache, later, 10).await, keys(&[1, 3]), "3, not 4");
        cache
            .record_push_prs(1, vec![no_pr(3), pr_read(1, 9, '1')], vec![], vec![], later)
            .await
            .unwrap();
        assert!(
            due(&cache, later, 10).await.is_empty(),
            "read again once; #9 is no longer new"
        );
    }

    /// Review of #430: "later" is on ngt's clock. GitHub's event times
    /// are on GitHub's: here one is 10 minutes ahead of ngt, and one
    /// 30 minutes behind. A read after ngt stored the push is later; a
    /// read before it is not, whatever GitHub's time says.
    #[tokio::test]
    async fn a_later_size_is_later_on_ngts_clock() {
        let (_dir, cache) = setup(
            "push-pr-clock",
            vec![
                EventRecord {
                    occurred_at_ms: T + 10 * 60_000,
                    ..ev(1, "push", "refs/heads/f", 'e')
                },
                EventRecord {
                    occurred_at_ms: T - 30 * 60_000,
                    ..ev(2, "push", "refs/heads/stored", '5')
                },
            ],
        )
        .await;
        // #43 at head `7`, read by the PR list before ngt stored the
        // pushes (at T), holds `5`.
        let mut d = detail(vec![], vec![]);
        d.pr = with_shape(
            with_ci(pr(1, 43, "Stored title", 10), Some(CiState::Success), None),
            Some(Some(SIZE)),
            None,
        );
        d.pr.details.as_mut().unwrap().head_sha = Some(oid('7'));
        d.commits = Some(PrCommits {
            messages: vec![CommitMessage {
                oid: oid('5'),
                message: "Stored".into(),
            }],
            total: 1,
        });
        cache.record_pr_detail(T - 60_000, d).await.unwrap();
        // Push 1's PR, read 1 minute after ngt stored it, at a later head.
        cache
            .record_push_prs(1, vec![pr_read(1, 60, '9')], vec![], vec![], T + 60_000)
            .await
            .unwrap();
        let page = cache
            .event_page(crate::events::Filter::default(), None, None, vec![1], 50)
            .await
            .unwrap();
        let row = |id: u64| {
            let r = page
                .rows
                .iter()
                .find(|r| r.event.key == format!("activity:{id}"))
                .unwrap();
            (r.pr, r.pr_size, r.pr_size_later)
        };
        assert_eq!(row(1), (Some(60), Some(SIZE), true), "read after it");
        assert_eq!(row(2), (Some(43), None, false), "read before it");
    }

    /// Review of #430: removing an old event removes its PR read too.
    #[tokio::test]
    async fn pruned_events_take_their_pr_reads() {
        let (dir, cache) = setup(
            "push-pr-prune",
            vec![
                ev(1, "push", "refs/heads/a", '1'),
                EventRecord {
                    occurred_at_ms: T + 60 * 24 * HOUR,
                    ..ev(2, "push", "refs/heads/b", '2')
                },
            ],
        )
        .await;
        cache
            .record_push_prs(1, vec![pr_read(1, 9, '1'), no_pr(2)], vec![], vec![], T)
            .await
            .unwrap();
        let stored = |path: &std::path::Path| -> Vec<String> {
            wait_until_closed(path);
            let conn = Connection::open(path).unwrap();
            let mut stmt = conn
                .prepare("SELECT event_key FROM event_pr_reads ORDER BY event_key")
                .unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let path = cache.path().to_owned();
        let quiet = RepoEvents {
            repo_db_id: 1,
            events: vec![],
            etag: None,
            complete_since_ms: None,
            not_modified: true,
            older_cursor: None,
        };
        let later = T + 91 * 24 * HOUR;
        cache.record_repo_events(quiet, later, later).await.unwrap();
        drop(cache);
        assert_eq!(stored(&path), keys(&[2]), "event 1 is past the retention");
        drop(dir);
    }

    /// NEX-314: a linked PR's title comes with the feed. A landing takes
    /// the title stored with it, as the PR was merged (review of #477: a
    /// title edited before a squash merge); a push the PR list's. No PR,
    /// no title; the agent's page does not read titles.
    #[tokio::test]
    async fn activity_rows_carry_their_prs_stored_title() {
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "activity-pr-title",
            vec![
                ev(1, "pr_merge", main, 'd'),
                ev(2, "push", "refs/heads/feature", '7'),
                ev(3, "push", "refs/heads/other", 'e'),
                ev(4, "pr_merge", main, 'c'),
            ],
        )
        .await;
        let mut d = detail(vec![], vec![]);
        d.pr = with_ci(pr(1, 43, "Stored title", 10), Some(CiState::Success), None);
        d.pr.details.as_mut().unwrap().head_sha = Some(oid('7'));
        cache.record_pr_detail(T, d).await.unwrap();
        cache
            .record_landed(
                landed(
                    vec![
                        commit(1, 'd', 0, PrLink::Pr(43), Some("Landed title")),
                        // A landing stored with no title: the PR list's.
                        commit(4, 'c', 0, PrLink::Pr(43), None),
                    ],
                    &[1, 4],
                    vec![],
                ),
                T,
                T,
            )
            .await
            .unwrap();
        let window = read::Window {
            since_ms: Some(T - 86_400_000),
            after: None,
            marks: Default::default(),
            now_ms: 0,
        };
        let feed = cache
            .event_feed(crate::events::Filter::default(), window, vec![1])
            .await
            .unwrap();
        let got: Vec<_> = feed
            .rows
            .iter()
            .map(|r| (r.event.key.as_str(), r.pr, r.pr_title.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("activity:1", Some(43), Some("Landed title")),
                ("activity:2", Some(43), Some("Stored title")),
                ("activity:3", None, None),
                ("activity:4", Some(43), Some("Stored title")),
            ]
        );
    }

    /// NEX-314 review: only a push to the PR's own head branch is a step
    /// between two versions of the PR. A landing push on main and a
    /// fast-forward of main to the PR's head link the PR, but not its
    /// branch. Second review: the row says whether its PR is stored as
    /// merged, so a push of an open PR's commit to main is no merge.
    #[tokio::test]
    async fn only_a_push_to_the_prs_own_branch_is_on_its_branch() {
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "activity-pr-branch",
            vec![
                ev(1, "push", main, 'd'),
                ev(2, "push", "refs/heads/feature", '7'),
                ev(3, "push", main, '7'),
                ev(4, "force_push", "refs/heads/other", '7'),
                ev(5, "push", main, 'e'),
            ],
        )
        .await;
        let mut d = detail(vec![], vec![]);
        d.pr = with_ci(pr(1, 43, "Stored title", 10), Some(CiState::Success), None);
        let details = d.pr.details.as_mut().unwrap();
        details.head_sha = Some(oid('7'));
        details.head_ref = Some("feature".into());
        cache.record_pr_detail(T, d).await.unwrap();
        // A merged PR whose head main moved to.
        let mut d = detail(vec![], vec![]);
        d.pr = with_ci(pr(1, 44, "Merged", 10), Some(CiState::Success), None);
        d.pr.state = PrState::Merged;
        let details = d.pr.details.as_mut().unwrap();
        details.head_sha = Some(oid('e'));
        details.head_ref = Some("fix".into());
        cache.record_pr_detail(T, d).await.unwrap();
        cache
            .record_landed(
                landed(
                    vec![commit(1, 'd', 0, PrLink::Pr(43), Some("Stored title"))],
                    &[1],
                    vec![],
                ),
                T,
                T,
            )
            .await
            .unwrap();
        let window = read::Window {
            since_ms: Some(T - 86_400_000),
            after: None,
            marks: Default::default(),
            now_ms: 0,
        };
        let feed = cache
            .event_feed(crate::events::Filter::default(), window, vec![1])
            .await
            .unwrap();
        let got: Vec<_> = feed
            .rows
            .iter()
            .map(|r| {
                let at = (r.pr_branch, r.on_default, r.pr_merged);
                (r.event.key.as_str(), r.pr, at)
            })
            .collect();
        assert_eq!(
            got,
            [
                ("activity:1", Some(43), (false, true, false)),
                ("activity:2", Some(43), (true, false, false)),
                ("activity:3", Some(43), (false, true, false)),
                ("activity:4", Some(43), (false, false, false)),
                ("activity:5", Some(44), (false, true, true)),
            ]
        );
    }

    #[tokio::test]
    async fn activity_pr_sizes_belong_to_the_event_head_or_its_landing() {
        let main = "refs/heads/main";
        let (_dir, cache) = setup(
            "activity-pr-size",
            vec![
                ev(1, "pr_merge", main, 'd'),
                ev(2, "push", "refs/heads/feature", '7'),
                ev(3, "push", "refs/heads/old", 'c'),
                ev(4, "push", main, '7'),
            ],
        )
        .await;
        let mut d = detail(vec![], vec![]);
        d.pr = with_shape(
            with_ci(pr(1, 43, "Stored title", 10), Some(CiState::Success), None),
            Some(Some(SIZE)),
            None,
        );
        d.pr.details.as_mut().unwrap().head_sha = Some(oid('7'));
        d.commits = Some(PrCommits {
            messages: vec![CommitMessage {
                oid: oid('c'),
                message: "Old".into(),
            }],
            total: 1,
        });
        cache.record_pr_detail(T, d).await.unwrap();
        cache
            .record_landed(
                landed(
                    vec![
                        commit(1, 'd', 0, PrLink::Pr(43), Some("Stored title")),
                        commit(4, '7', 0, PrLink::None, None),
                    ],
                    &[1, 4],
                    vec![],
                ),
                T,
                T,
            )
            .await
            .unwrap();
        let filter = crate::events::Filter::default();
        let window = read::Window {
            since_ms: Some(T - 86_400_000),
            after: None,
            marks: Default::default(),
            now_ms: 0,
        };
        let feed = cache
            .event_feed(filter.clone(), window, vec![1])
            .await
            .unwrap();
        // `c` is in #5 and #43: the push links to neither.
        let expected = [
            (Some(SIZE), false),
            (Some(SIZE), false),
            (None, false),
            (None, false),
        ];
        for (row, size) in feed.rows.iter().zip(expected) {
            assert_eq!((row.pr_size, row.pr_size_later), size, "{}", row.event.key);
        }
        let page = cache
            .event_page(filter, None, None, vec![1], 50)
            .await
            .unwrap();
        for row in &page.rows {
            let same = feed
                .rows
                .iter()
                .find(|f| f.event.key == row.event.key)
                .unwrap();
            assert_eq!(row.pr_size, same.pr_size);
            assert_eq!(row.pr_size_later, same.pr_size_later);
        }
        // A new PR head must not lend its size to an old push.
        let mut moved = with_ci(pr(1, 43, "Stored title", 11), Some(CiState::Success), None);
        moved.details.as_mut().unwrap().head_sha = Some(oid('8'));
        cache
            .record_section_fetch(fetch("s", T + 1, true, vec![moved]))
            .await
            .unwrap();
        let page = cache
            .event_page(crate::events::Filter::default(), None, None, vec![1], 50)
            .await
            .unwrap();
        assert!(page.rows.iter().all(|r| r.pr_size.is_none()));
    }
}

// NEX-173: each open PR's changed files, change areas and the overlap map.

const HEAD_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// An open PR with a known head and base.
fn on_base(repo: u64, number: u64, head: &str, base: &str, updated: i64) -> PrRecord {
    let mut p = with_ci(pr(repo, number, "t", updated), Some(CiState::Success), None);
    let d = p.details.as_mut().unwrap();
    d.head_sha = Some(head.into());
    d.base_ref = Some(base.into());
    p
}

fn file_list(
    head: &str,
    base: &str,
    paths: &[&str],
    total: u64,
    at: i64,
) -> crate::files::FileList {
    crate::files::FileList {
        head_oid: head.into(),
        base_ref: base.into(),
        files: paths
            .iter()
            .map(|p| crate::files::ChangedFile {
                path: (*p).into(),
                additions: 2,
                deletions: 1,
                change: Some(crate::files::ChangeType::Modified),
            })
            .collect(),
        total,
        fetched_at_ms: at,
    }
}

fn paths_of(v: &PrView) -> Option<Vec<String>> {
    v.files
        .as_ref()
        .map(|l| l.files.iter().map(|f| f.path.clone()).collect())
}

/// A file list holds only for the head and base it was read for; an
/// older read and a cut read for the same head change nothing; a newer
/// whole read replaces it, in one piece. The list's areas reach the
/// row without its files.
#[tokio::test]
async fn file_lists_hold_for_their_head_and_never_get_shorter() {
    let dir = Dir::new("file-lists");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch(
            "s",
            100,
            true,
            vec![on_base(1, 1, HEAD_A, "main", 10)],
        ))
        .await
        .unwrap();
    assert!(
        cache
            .get_pr(id(1, 1))
            .await
            .unwrap()
            .unwrap()
            .files
            .is_none()
    );
    assert_eq!(cache.files_due("s".into(), 10).await.unwrap(), ["PR_1_1"]);

    let whole = file_list(
        HEAD_A,
        "main",
        &["src/api/a.rs", "tests/a.rs", "Cargo.lock"],
        3,
        200,
    );
    let stored = cache
        .record_pr_files(vec![
            ("PR_1_1".into(), whole.clone()),
            ("PR_not_cached".into(), whole.clone()),
        ])
        .await
        .unwrap();
    assert_eq!(stored, 1, "a PR the cache does not hold is left out");
    let v = cache.get_pr(id(1, 1)).await.unwrap().unwrap();
    assert_eq!(
        paths_of(&v).unwrap(),
        ["Cargo.lock", "src/api/a.rs", "tests/a.rs"]
    );
    assert!(cache.files_due("s".into(), 10).await.unwrap().is_empty());
    let areas = v.summary.details.as_ref().unwrap().areas.clone().unwrap();
    assert_eq!(
        crate::files::areas_line(&areas.areas, 5),
        "generated 1 · src/api/ 1 · tests 1"
    );
    assert_eq!(
        (areas.listed, areas.total, areas.fetched_at_ms),
        (3, 3, 200)
    );
    let listed = cache.section("s".into(), 10).await.unwrap().prs;
    assert_eq!(listed[0].details.as_ref().unwrap().areas, Some(areas));

    // An older read changes nothing; nor does a cut one for the same head.
    // Older, though longer: still nothing.
    let older = file_list(HEAD_A, "main", &["w.rs", "x.rs", "y.rs", "z.rs"], 4, 150);
    let cut = file_list(HEAD_A, "main", &["src/api/a.rs"], 3, 300);
    cache
        .record_pr_files(vec![("PR_1_1".into(), older), ("PR_1_1".into(), cut)])
        .await
        .unwrap();
    let v = cache.get_pr(id(1, 1)).await.unwrap().unwrap();
    assert_eq!(paths_of(&v).unwrap().len(), 3);
    assert_eq!(v.files.as_ref().unwrap().fetched_at_ms, 200);

    // A new head: the stored list is not known for it, and is due.
    cache
        .record_section_fetch(fetch(
            "s",
            400,
            true,
            vec![on_base(1, 1, HEAD_B, "main", 20)],
        ))
        .await
        .unwrap();
    let v = cache.get_pr(id(1, 1)).await.unwrap().unwrap();
    assert!(v.files.is_none(), "a list for another head is unknown");
    assert_eq!(v.summary.details.as_ref().unwrap().areas, None);
    assert_eq!(cache.files_due("s".into(), 10).await.unwrap(), ["PR_1_1"]);
    // A cut list for the new head replaces the old head's whole list,
    // and stays cut.
    cache
        .record_pr_files(vec![(
            "PR_1_1".into(),
            file_list(HEAD_B, "main", &["b.rs"], 250, 500),
        )])
        .await
        .unwrap();
    let v = cache.get_pr(id(1, 1)).await.unwrap().unwrap();
    let l = v.files.as_ref().unwrap();
    assert_eq!((l.files.len(), l.total, l.complete()), (1, 250, false));
    assert!(cache.files_due("s".into(), 10).await.unwrap().is_empty());

    // A retargeted PR: unknown again.
    cache
        .record_section_fetch(fetch(
            "s",
            600,
            true,
            vec![on_base(1, 1, HEAD_B, "release", 30)],
        ))
        .await
        .unwrap();
    assert!(
        cache
            .get_pr(id(1, 1))
            .await
            .unwrap()
            .unwrap()
            .files
            .is_none()
    );

    // The schema refuses a list longer than its count.
    let conn = Connection::open(cache.path()).unwrap();
    assert!(
        conn.execute("UPDATE pr_file_lists SET listed = total + 1", [],)
            .is_err()
    );
    assert!(
        conn.execute("UPDATE pr_file_list_files SET change_type = 'MODIFIED'", [],)
            .is_err()
    );
}

/// The overlap map: open PRs in my world on one repo and base, grouped
/// by the files they share; cut and unread lists are not known; closed
/// PRs and other bases stay out. The PR view says the same for one PR.
#[tokio::test]
async fn open_prs_overlap_on_their_repo_and_base() {
    let dir = Dir::new("overlap");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut closed = on_base(1, 6, HEAD_A, "main", 60);
    closed.state = PrState::Closed;
    cache
        .record_section_fetch(fetch(
            "s",
            100,
            true,
            vec![
                on_base(1, 1, HEAD_A, "main", 10),
                on_base(1, 2, HEAD_A, "main", 20),
                on_base(1, 3, HEAD_A, "main", 30),
                on_base(1, 4, HEAD_A, "release", 40),
                on_base(1, 5, HEAD_A, "main", 50),
                closed,
                on_base(1, 7, HEAD_A, "main", 70),
                on_base(2, 8, HEAD_A, "main", 80),
            ],
        ))
        .await
        .unwrap();
    let l = |paths: &[&str]| file_list(HEAD_A, "main", paths, paths.len() as u64, 200);
    cache
        .record_pr_files(vec![
            ("PR_1_1".into(), l(&["a.rs", "b.rs"])),
            ("PR_1_2".into(), l(&["a.rs", "b.rs", "c.rs"])),
            ("PR_1_3".into(), l(&["c.rs"])),
            (
                "PR_1_4".into(),
                file_list(HEAD_A, "release", &["a.rs"], 1, 200),
            ),
            (
                "PR_1_5".into(),
                file_list(HEAD_A, "main", &["a.rs"], 300, 200),
            ),
            ("PR_1_6".into(), l(&["a.rs"])),
            ("PR_2_8".into(), l(&["a.rs"])),
        ])
        .await
        .unwrap();
    let map = cache.overlap(None, 900).await.unwrap();
    let groups: Vec<(Vec<u64>, Vec<String>)> = map
        .groups
        .iter()
        .map(|g| {
            (
                g.prs.iter().map(|m| m.pr.id.number).collect(),
                g.paths.clone(),
            )
        })
        .collect();
    assert_eq!(
        groups,
        [
            (vec![2, 1], vec!["a.rs".to_owned(), "b.rs".to_owned()]),
            (vec![3, 2], vec!["c.rs".to_owned()]),
        ]
    );
    assert_eq!(map.groups[0].base, "main");
    assert_eq!(map.groups[0].repo, "org/repo1");
    let not_known: Vec<(u64, &str)> = map
        .not_known
        .iter()
        .map(|n| (n.pr.id.number, n.why.code()))
        .collect();
    assert_eq!(not_known, [(7, "not_read"), (5, "cut")]);
    assert_eq!((map.prs, map.repos), (7, 2), "the closed PR is out");
    assert_eq!(cache.overlap(Some(2), 900).await.unwrap().prs, 1);
    // NEX-321: the TUI's scope leaves repo 2's PR out, and counts it.
    let scope = crate::scope::Scope::parse(None, "-org/repo2").unwrap();
    let scoped = cache
        .overlap_in(std::sync::Arc::new(scope), 900)
        .await
        .unwrap();
    assert_eq!((scoped.prs, scoped.repos, scoped.outside), (6, 1, 1));
    assert_eq!(scoped.groups, map.groups, "repo 2's PR was in no group");

    let v = cache.get_pr(id(1, 2)).await.unwrap().unwrap();
    let o = v.overlap.unwrap();
    let with: Vec<(u64, Vec<String>)> = o
        .with
        .iter()
        .map(|(p, paths)| (p.id.number, paths.clone()))
        .collect();
    assert_eq!(
        with,
        [
            (1, vec!["a.rs".to_owned(), "b.rs".to_owned()]),
            (3, vec!["c.rs".to_owned()])
        ]
    );
    // #1 and #3 known; #5 (cut) and #7 (not read) not known; #4 is on
    // another base, #6 closed, #8 in another repo.
    assert_eq!((o.compared, o.not_known, o.complete), (2, 2, true));
    assert!(!o.none());
    // A PR with nothing shared, but others not known: never "none".
    let v = cache.get_pr(id(1, 4)).await.unwrap().unwrap();
    let o = v.overlap.unwrap();
    assert!(o.with.is_empty() && o.compared == 0 && o.none());
    // No overlap for a PR whose own list is not known, or that is closed.
    assert!(
        cache
            .get_pr(id(1, 7))
            .await
            .unwrap()
            .unwrap()
            .overlap
            .is_none()
    );
    assert!(
        cache
            .get_pr(id(1, 6))
            .await
            .unwrap()
            .unwrap()
            .overlap
            .is_none()
    );
}

/// NEX-173: the overlap map and a PR view read at the limit: 1,000 open
/// PRs with 100 files each. Ignored: run by hand in release for the
/// numbers (`--ignored --nocapture`).
#[tokio::test]
#[ignore = "timing; run by hand"]
async fn overlap_of_a_thousand_prs_reads_fast() {
    let dir = Dir::new("overlap-timing");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let prs: Vec<PrRecord> = (1..=1_000)
        .map(|n| on_base(1, n, HEAD_A, "main", n as i64))
        .collect();
    cache
        .record_section_fetch(fetch("s", 100, true, prs))
        .await
        .unwrap();
    let lists: Vec<(String, crate::files::FileList)> = (1..=1_000u64)
        .map(|n| {
            let paths: Vec<String> = (0..90)
                .map(|k| format!("crates/pr{n}/src/m{k}.rs"))
                .chain((0..10).map(|k| format!("shared/a{}/mod.rs", (n * 7 + k) % 400)))
                .collect();
            let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
            (
                format!("PR_1_{n}"),
                file_list(HEAD_A, "main", &refs, 100, 200),
            )
        })
        .collect();
    let start = Instant::now();
    for chunk in lists.chunks(50) {
        cache.record_pr_files(chunk.to_vec()).await.unwrap();
    }
    let write = start.elapsed();
    let start = Instant::now();
    let map = cache.overlap(None, 300).await.unwrap();
    let read = start.elapsed();
    let start = Instant::now();
    let v = cache.get_pr(id(1, 500)).await.unwrap().unwrap();
    let pr = start.elapsed();
    let start = Instant::now();
    cache.section("s".into(), 1_000).await.unwrap();
    let list = start.elapsed();
    eprintln!(
        "write 1,000 lists {write:?}; map {read:?} ({} groups); PR view {pr:?} ({} sharing); \
         list {list:?}",
        map.groups.len(),
        v.overlap.unwrap().with.len()
    );
}

/// NEX-187: a read never waits behind a write. While a long write holds
/// the writer thread, a search answers; the write still finishes. A read
/// job cannot write: its connection is `query_only`.
#[tokio::test]
async fn a_read_never_waits_behind_a_write_and_cannot_write() {
    use std::time::Duration;
    let dir = Dir::new("read-beside-write");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "token refresh", 10)]))
        .await
        .unwrap();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let mut slow = Box::pin(cache.call(move |_| {
        let _ = wait.recv();
        Ok(())
    }));
    let _ = tokio::time::timeout(Duration::ZERO, &mut slow).await;
    let found = tokio::time::timeout(Duration::from_secs(5), cache.search("token".into(), 10))
        .await
        .expect("the read waited for the write")
        .unwrap();
    assert_eq!(found.total, 1);
    go.send(()).unwrap();
    slow.await.unwrap();
    let wrote = cache
        .read(|c| {
            c.execute("DELETE FROM pull_requests", [])
                .map_err(|e| Error::cache("delete", e))
        })
        .await;
    assert!(wrote.is_err(), "a read job wrote");
    assert_eq!(cache.search("token".into(), 10).await.unwrap().total, 1);
}

/// NEX-187, NEX-83: a prune empties the WAL even while a read holds a
/// snapshot. Emptying it waits for that read; the pruned text then
/// leaves the WAL.
#[tokio::test]
async fn a_prune_empties_the_wal_while_a_read_holds_a_snapshot() {
    use std::time::Duration;
    let dir = Dir::new("prune-beside-read");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let path = cache.path().to_owned();
    cache
        .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "secretword", 10)]))
        .await
        .unwrap();
    // The PR leaves its section, and the prune is due.
    cache
        .record_section_fetch(fetch("s", 200, true, vec![]))
        .await
        .unwrap();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let (holding, held) = tokio::sync::oneshot::channel::<()>();
    let reader = tokio::spawn({
        let cache = cache.clone();
        async move {
            cache
                .read(move |c| {
                    let tx = c
                        .unchecked_transaction()
                        .map_err(|e| Error::cache("begin", e))?;
                    tx.query_row("SELECT count(*) FROM pull_requests", [], |r| {
                        r.get::<_, i64>(0)
                    })
                    .map_err(|e| Error::cache("count", e))?;
                    let _ = holding.send(());
                    let _ = wait.recv();
                    Ok(())
                })
                .await
        }
    });
    held.await.unwrap();
    let pruner = tokio::spawn({
        let cache = cache.clone();
        async move { cache.prune(100 + 400 * 86_400_000, vec!["s".into()]).await }
    });
    // The prune has committed while the read still holds its snapshot:
    // emptying the WAL now waits for the read.
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let left: i64 = Connection::open(&path)
            .unwrap()
            .query_row("SELECT count(*) FROM pull_requests", [], |r| r.get(0))
            .unwrap();
        if left == 0 {
            break;
        }
        assert!(Instant::now() < end, "the prune did not commit");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    go.send(()).unwrap();
    reader.await.unwrap().unwrap();
    assert_eq!(pruner.await.unwrap().unwrap(), 1);
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    let size = std::fs::metadata(PathBuf::from(wal))
        .map(|m| m.len())
        .unwrap_or(0);
    assert_eq!(size, 0, "the WAL still holds the pruned pages");
}

/// NEX-145: the session drops an old search when a newer one comes. Its
/// read must not run after a long one: of N reads queued behind a slow
/// read whose first N-1 callers left, only the last runs (NEX-187: reads
/// queue only behind reads). A write whose caller left still runs as a
/// whole.
#[tokio::test]
async fn a_read_whose_caller_left_never_runs_but_a_write_does() {
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;
    let dir = Dir::new("left-reads");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    // A read that holds the reader thread until the test lets it go.
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let mut slow = Box::pin(cache.read(move |_| {
        let _ = wait.recv();
        Ok(())
    }));
    // Polled once: the job is queued, and the test does not wait for it.
    let _ = tokio::time::timeout(Duration::ZERO, &mut slow).await;
    let ran = Arc::new(AtomicUsize::new(0));
    let job = |ran: Arc<AtomicUsize>| {
        move |c: &mut Connection| {
            ran.fetch_add(1, Ordering::SeqCst);
            c.query_row("SELECT 0", [], |r| r.get::<_, i64>(0))
                .map_err(|e| Error::cache("count", e))
        }
    };
    for _ in 0..4 {
        let left = cache.read(job(ran.clone()));
        let _ = tokio::time::timeout(Duration::ZERO, left).await;
    }
    let wrote = Arc::new(AtomicUsize::new(0));
    let _ = tokio::time::timeout(Duration::ZERO, cache.call(job(wrote.clone()))).await;
    let newest = cache.read(job(ran.clone()));
    go.send(()).unwrap();
    slow.await.unwrap();
    assert_eq!(newest.await.unwrap(), 0);
    assert_eq!(ran.load(Ordering::SeqCst), 1, "reads that ran");
    // The writer thread runs calls in order (ADR 0029): once a later one
    // is done, the one whose caller left has run too (NEX-249).
    cache.call(|_| Ok(())).await.unwrap();
    assert_eq!(
        wrote.load(Ordering::SeqCst),
        1,
        "a `call` whose caller left"
    );
}

/// NEX-33: `:xray pr`. A PR's commit list, its commits' files, and each
/// thread's commit.
mod xray {
    use super::*;
    use crate::xray::{Commit, CommitFile, CommitFiles, CommitList};

    fn oid(c: char) -> String {
        c.to_string().repeat(40)
    }

    fn commit(c: char) -> Commit {
        Commit {
            oid: oid(c),
            headline: format!("commit {c}"),
            author_name: Some("Lena".into()),
            author_login: None,
            authored_at_ms: None,
            committed_at_ms: 5,
            additions: 1,
            deletions: 2,
            changed_files: None,
            facts: None,
        }
    }

    fn list(cs: &[char], total: u64, at: i64) -> CommitList {
        CommitList {
            head_oid: oid(*cs.last().unwrap()),
            commits: cs.iter().map(|c| commit(*c)).collect(),
            total,
            fetched_at_ms: at,
            versions: None,
        }
    }

    /// NEX-352: `:xray path` completes from every stored file list of
    /// the repo (open PRs, merged PRs, commits), each path once, in byte
    /// order, by the repo's name in any case. Another repo's paths stay
    /// out, and so does a path with a character the bar cannot show.
    #[tokio::test]
    async fn a_repos_paths_come_from_every_stored_file_list() {
        use crate::xray::path::{Facts, MergedPr, OwnersFile, PathKind, Slice};
        let (_dir, cache) = seeded("xray-repo-paths").await;
        let facts = Facts {
            repo: write::RepoRecord {
                db_id: 1,
                node_id: "R_1".into(),
                full_name: "org/repo1".into(),
                is_private: false,
            },
            branch: Some("main".into()),
            kind: PathKind::File,
            owners: OwnersFile::None,
            owner_errors: None,
        };
        assert!(
            cache
                .record_path_facts("src/lib.rs".into(), facts, 200)
                .await
                .unwrap()
        );
        cache
            .record_section_fetch(fetch("t", 200, true, vec![pr(2, 1, "b", 10)]))
            .await
            .unwrap();
        cache
            .record_pr_files(vec![
                (
                    "PR_1_1".into(),
                    file_list(HEAD_A, "main", &["src/lib.rs", "README.md"], 2, 200),
                ),
                (
                    "PR_2_1".into(),
                    file_list(HEAD_A, "main", &["other/repo.rs"], 1, 200),
                ),
            ])
            .await
            .unwrap();
        let merged = MergedPr {
            number: 9,
            title: "merged".into(),
            author: None,
            author_kind: ngt_proto::AuthorKind::User,
            merged_at_ms: 100,
            merge_oid: None,
            files: vec![
                "src/lib.rs".into(),
                "docs/a b.md".into(),
                "bad\u{202e}txt".into(),
            ],
            files_total: 3,
            reviews: Vec::new(),
            reviews_total: 0,
        };
        assert!(
            cache
                .record_merged_slice(
                    1,
                    Slice {
                        branch: "main".into(),
                        from_ms: 0,
                        to_ms: 200,
                        prs: vec![merged],
                        fetched_at_ms: 200,
                    },
                )
                .await
                .unwrap()
        );
        cache
            .record_pr_commits(id(1, 1), list(&['a'], 1, 5))
            .await
            .unwrap();
        cache
            .record_commit_files(1, oid('a'), files(&["src/main.rs"], true))
            .await
            .unwrap();
        let all = crate::complete::PATHS_KEPT;
        assert_eq!(
            cache.repo_paths("ORG/Repo1".into(), all).await.unwrap(),
            Some((
                vec![
                    "README.md".to_owned(),
                    "docs/a b.md".into(),
                    "src/lib.rs".into(),
                    "src/main.rs".into()
                ],
                false
            ))
        );
        // A cut keeps the path in the most stored file lists (`src/lib.rs`
        // is in an open PR's and a merged PR's list), and says it cut.
        assert_eq!(
            cache.repo_paths("org/repo1".into(), 1).await.unwrap(),
            Some((vec!["src/lib.rs".to_owned()], true))
        );
        assert_eq!(
            cache.repo_paths("org/repo2".into(), all).await.unwrap(),
            Some((vec!["other/repo.rs".to_owned()], false))
        );
        assert_eq!(
            cache.repo_paths("org/repo2".into(), 1).await.unwrap(),
            Some((vec!["other/repo.rs".to_owned()], false))
        );
        assert_eq!(
            cache.repo_paths("org/none".into(), all).await.unwrap(),
            None,
            "the cache does not hold the repo (NEX-393)"
        );
    }

    #[tokio::test]
    async fn an_unlanded_commit_reads_its_stored_commit_list_headline() {
        let (_dir, cache) = seeded("unlanded-list-headline").await;
        cache
            .record_pr_commits(id(1, 1), list(&['a', 'b'], 2, 1))
            .await
            .unwrap();
        let got = cache
            .landing_runs("org/repo1".into(), oid('b'))
            .await
            .unwrap();
        assert_eq!(got.headline.as_deref(), Some("commit b"));
        assert_eq!(got.landed_at_ms, None);
        assert!(!got.complete);
        assert!(got.runs.is_empty());
    }

    fn files(paths: &[&str], complete: bool) -> CommitFiles {
        CommitFiles {
            files: paths
                .iter()
                .map(|p| CommitFile {
                    path: (*p).into(),
                    previous_path: None,
                    status: crate::diff::FileStatus::Modified,
                    lines: Some(crate::xray::LineCounts {
                        additions: 1,
                        deletions: 0,
                    }),
                    patch: None,
                })
                .collect(),
            complete,
            fetched_at_ms: 9,
            patches: false,
        }
    }

    async fn seeded(name: &str) -> (Dir, Cache) {
        let dir = Dir::new(name);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
            .await
            .unwrap();
        (dir, cache)
    }

    /// NEX-258 (commit steps): a list read with patches keeps each file's
    /// patch, and a later read gets them; a list stored without patches
    /// has none to give, and a read with patches replaces it even when it
    /// is whole. The schema refuses a patch in a list without patches.
    #[tokio::test]
    async fn commit_patches_are_kept_with_their_list() {
        let (_dir, cache) = seeded("xray-patches").await;
        let id = id(1, 1);
        let oid = oid('a');
        cache
            .record_pr_commits(id.clone(), list(&['a'], 1, 5))
            .await
            .unwrap();
        assert!(
            cache
                .record_commit_files(1, oid.clone(), files(&["a.rs"], true))
                .await
                .unwrap()
        );
        assert_eq!(
            cache.commit_patches(1, oid.clone()).await.unwrap(),
            None,
            "no patches"
        );
        let mut with = files(&["a.rs", "b.png"], true);
        with.patches = true;
        with.files[0].patch = Some("@@ -1 +1 @@\n-a\n+b".into());
        assert!(
            cache
                .record_commit_files(1, oid.clone(), with.clone())
                .await
                .unwrap()
        );
        assert_eq!(
            cache.commit_patches(1, oid.clone()).await.unwrap(),
            Some(with.clone())
        );
        // The tree's read leaves the text out, and says so.
        let stored = cache.xray(id).await.unwrap();
        let tree = &stored.files[&oid];
        assert!(!tree.patches && tree.files[0].patch.is_none());
        let path = cache.path().to_owned();
        drop(cache);
        let conn = Connection::open(path).unwrap();
        conn.execute("UPDATE commit_file_lists SET patches = 0", [])
            .unwrap();
        assert!(
            conn.execute(
                "INSERT INTO commit_files (repo_db_id, oid, position, path, status, additions,
                                           deletions, patch)
                 VALUES (1, ?1, 9, 'c.rs', 'modified', 1, 0, 'x')",
                [&oid],
            )
            .is_err(),
            "a patch in a list without patches"
        );
    }

    /// A list round-trips with an unknown file count kept unknown. An
    /// older read never replaces a newer one, and a cut read never
    /// replaces a longer one for the same head; a new head does.
    #[tokio::test]
    async fn a_commit_list_is_replaced_only_by_newer_news() {
        let (_dir, cache) = seeded("xray-list").await;
        assert_eq!(cache.xray(id(1, 1)).await.unwrap().commits, None);
        let good = list(&['a', 'b'], 2, 1_000);
        assert!(
            cache
                .record_pr_commits(id(1, 1), good.clone())
                .await
                .unwrap()
        );
        let stored = cache.xray(id(1, 1)).await.unwrap().commits.unwrap();
        assert_eq!(stored, good);
        assert_eq!(stored.commits[0].changed_files, None, "unknown, never 0");

        let older = list(&['a', 'c'], 2, 500);
        assert!(!cache.record_pr_commits(id(1, 1), older).await.unwrap());
        let mut shorter = list(&['a', 'b'], 2, 2_000);
        shorter.commits.pop();
        assert!(!cache.record_pr_commits(id(1, 1), shorter).await.unwrap());
        assert_eq!(cache.xray(id(1, 1)).await.unwrap().commits.unwrap(), good);

        let pushed = list(&['a', 'b', 'c'], 3, 3_000);
        assert!(
            cache
                .record_pr_commits(id(1, 1), pushed.clone())
                .await
                .unwrap()
        );
        assert_eq!(cache.xray(id(1, 1)).await.unwrap().commits.unwrap(), pushed);
        // A PR the cache does not hold stores nothing.
        assert!(!cache.record_pr_commits(id(1, 9), pushed).await.unwrap());
    }

    /// The schema refuses what the code must never write: more commits
    /// than GitHub counts, an oid that is not one.
    #[tokio::test]
    async fn the_schema_refuses_a_bad_commit_list() {
        let (_dir, cache) = seeded("xray-schema").await;
        cache
            .record_pr_commits(id(1, 1), list(&['a'], 1, 1))
            .await
            .unwrap();
        let conn = Connection::open(cache.path()).unwrap();
        assert!(
            conn.execute_batch("UPDATE pr_commit_lists SET total = 0")
                .is_err()
        );
        assert!(
            conn.execute_batch("UPDATE pr_commit_list_commits SET oid = 'HEAD'")
                .is_err()
        );
    }

    /// A commit's files are kept only for a commit a stored list names; a
    /// whole list stays for good, a cut one gives way to a longer one.
    #[tokio::test]
    async fn commit_files_stay_whole_and_belong_to_a_listed_commit() {
        let (_dir, cache) = seeded("xray-files").await;
        assert!(
            !cache
                .record_commit_files(1, oid('a'), files(&["a.rs"], true))
                .await
                .unwrap(),
            "no list names the commit yet"
        );
        cache
            .record_pr_commits(id(1, 1), list(&['a', 'b'], 2, 1))
            .await
            .unwrap();
        let cut = files(&["a.rs"], false);
        assert!(cache.record_commit_files(1, oid('a'), cut).await.unwrap());
        let whole = files(&["a.rs", "b.rs"], true);
        assert!(
            cache
                .record_commit_files(1, oid('a'), whole.clone())
                .await
                .unwrap()
        );
        assert!(
            !cache
                .record_commit_files(1, oid('a'), files(&["c.rs"], true))
                .await
                .unwrap(),
            "a commit never changes"
        );
        let stored = cache.xray(id(1, 1)).await.unwrap();
        assert_eq!(stored.files.get(&oid('a')), Some(&whole));
        assert!(!stored.files.contains_key(&oid('b')));
    }

    /// NEX-244: a cache from before step 46 stored a binary file's
    /// missing count as 0/0. The upgrade makes a 0/0 row "no count", as
    /// the same answer read now would: since step 47 (review of #294) a
    /// rename with no patch and 0/0 too, as a renamed binary that changed
    /// reads the same. Real counts stay. The schema refuses half a count.
    /// Stored compared files and their triggers stay.
    #[tokio::test]
    async fn stored_zero_counts_become_unknown_on_upgrade() {
        use crate::xray::LineCounts;
        let (dir, cache) = seeded("xray-files-upgrade").await;
        cache
            .record_pr_commits(id(1, 1), list(&['a'], 1, 1))
            .await
            .unwrap();
        let paths = ["logo.png", "moved.rs", "lib.rs"];
        cache
            .record_commit_files(1, oid('a'), files(&paths, true))
            .await
            .unwrap();
        // A stored compare: step 46 builds its table again.
        let file = |path: &str, lines| crate::xray::compare::CompareFile {
            path: path.into(),
            previous_path: None,
            status: crate::diff::FileStatus::Modified,
            dir: false,
            a_blob: Some(oid('1')),
            b_blob: Some(oid('2')),
            lines,
            from_base: None,
        };
        let compared = crate::xray::compare::Compare {
            a: oid('a'),
            b: oid('b'),
            base_oid: oid('f'),
            a_base: Some(oid('0')),
            b_base: Some(oid('0')),
            how: crate::xray::compare::How::Rewritten,
            files: vec![
                file(
                    "a.rs",
                    crate::xray::compare::Lines::Counted {
                        additions: 3,
                        deletions: 1,
                    },
                ),
                file("b.png", crate::xray::compare::Lines::Binary),
                file("c.rs", crate::xray::compare::Lines::NotCounted),
            ],
            complete: true,
            fetched_at_ms: 1_000,
            own_complete: None,
        };
        assert!(
            cache
                .record_version_compare(id(1, 1), compared.clone())
                .await
                .unwrap()
        );
        // A push's compare with a rename GitHub sent as 0/0 (review of
        // #294): no count after the upgrade.
        let mut pushed = compared.clone();
        pushed.how = crate::xray::compare::How::Pushed;
        pushed.b = oid('c');
        let mut moved_file = file(
            "moved.zip",
            crate::xray::compare::Lines::Counted {
                additions: 0,
                deletions: 0,
            },
        );
        moved_file.status = crate::diff::FileStatus::Renamed;
        moved_file.previous_path = Some("old.zip".into());
        pushed.files = vec![moved_file];
        assert!(
            cache
                .record_version_compare(id(1, 1), pushed)
                .await
                .unwrap()
        );
        let path = cache.path().to_owned();
        drop(cache);
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(UNDO_58).unwrap();
        conn.execute_batch(UNDO_57).unwrap();
        conn.execute_batch(
            "UPDATE commit_files SET additions = 0, deletions = 0 WHERE path <> 'lib.rs';
             UPDATE commit_files SET status = 'renamed' WHERE path = 'moved.rs';
             UPDATE commit_files SET additions = 3, deletions = 2 WHERE path = 'lib.rs';",
        )
        .unwrap();
        drop(conn);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let stored = cache.xray(id(1, 1)).await.unwrap();
        let lines: Vec<_> = stored.files[&oid('a')]
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.lines))
            .collect();
        let counts = |additions, deletions| {
            Some(LineCounts {
                additions,
                deletions,
            })
        };
        assert_eq!(
            lines,
            [
                ("logo.png", None),
                ("moved.rs", None),
                ("lib.rs", counts(3, 2)),
            ]
        );
        assert_eq!(
            cache
                .version_compare(id(1, 1), oid('a'), oid('b'))
                .await
                .unwrap(),
            Some(compared),
            "compared files stay"
        );
        let pushed = cache
            .version_compare(id(1, 1), oid('a'), oid('c'))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(pushed.files[0].lines, crate::xray::compare::Lines::NotGiven);
        drop(cache);
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        let triggers: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_schema
                 WHERE type = 'trigger' AND tbl_name = 'version_compare_files'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(triggers, 2, "the compare triggers are made again");
        assert!(
            conn.execute(
                "UPDATE commit_files SET additions = NULL WHERE path = 'lib.rs'",
                []
            )
            .is_err(),
            "half a count"
        );
    }

    /// The daily prune drops a commit's files, and their paths leave the
    /// file, once no stored list names the commit; files of a listed
    /// commit stay.
    #[tokio::test]
    async fn the_prune_drops_files_no_list_names() {
        for daily in [false, true] {
            let (_dir, cache) = seeded(if daily {
                "xray-prune-daily"
            } else {
                "xray-prune"
            })
            .await;
            cache
                .record_pr_commits(id(1, 1), list(&['a', 'b'], 2, 1))
                .await
                .unwrap();
            for (c, path) in [('a', "src/zqxkeptpath.rs"), ('b', "src/wvbgonepath.rs")] {
                cache
                    .record_commit_files(1, oid(c), files(&[path], true))
                    .await
                    .unwrap();
            }
            // A force push: `b` left the PR.
            cache
                .record_pr_commits(id(1, 1), list(&['a', 'c'], 2, 2))
                .await
                .unwrap();
            let now = 1_000;
            if daily {
                cache.prune_if_due(now, vec!["s".into()]).await.unwrap();
            } else {
                cache.prune(now, vec!["s".into()]).await.unwrap();
            }
            let stored = cache.xray(id(1, 1)).await.unwrap();
            assert!(stored.files.contains_key(&oid('a')), "listed: kept");
            let conn = Connection::open(cache.path()).unwrap();
            let left: i64 = conn
                .query_row("SELECT count(*) FROM commit_file_lists", [], |r| r.get(0))
                .unwrap();
            assert_eq!(left, 1);
            drop(conn);
            let bytes = file_bytes(&cache);
            assert!(holds(&bytes, "zqxkeptpath"));
            assert!(!holds(&bytes, "wvbgonepath"), "pruned text left the file");
        }
    }

    /// Each thread's commit round-trips: an oid, "GitHub names none", and
    /// not asked, which reads as missing.
    #[tokio::test]
    async fn a_threads_commit_keeps_not_asked_apart_from_none() {
        let (_dir, cache) = seeded("xray-thread-commits").await;
        let mut d = detail(
            vec![],
            vec![
                thread("T_1", false, &[1]),
                thread("T_2", false, &[2]),
                thread("T_3", true, &[3]),
            ],
        );
        d.thread_commits = [("T_1".to_owned(), Some(oid('a'))), ("T_2".to_owned(), None)].into();
        cache.record_pr_detail(200, d).await.unwrap();
        let got = stored(&cache).await.thread_commits;
        assert_eq!(
            got,
            [("T_1".to_owned(), Some(oid('a'))), ("T_2".to_owned(), None)].into()
        );
        // The schema keeps an oid only with "asked", and only an oid.
        let conn = Connection::open(cache.path()).unwrap();
        assert!(
            conn.execute_batch(
                "UPDATE review_threads SET commit_oid = 'x' WHERE thread_node_id = 'T_2'"
            )
            .is_err()
        );
        assert!(
            conn.execute_batch(
                "UPDATE review_threads SET commit_known = 0 WHERE thread_node_id = 'T_1'"
            )
            .is_err()
        );
    }

    /// A thread stored before step 42 reads as not known after the
    /// upgrade: never as "GitHub named no commit".
    #[tokio::test]
    async fn a_thread_from_before_the_step_has_no_known_commit() {
        let dir = Dir::new("xray-upgrade");
        let path = {
            let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            c.record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
                .await
                .unwrap();
            let mut d = detail(vec![], vec![thread("T_1", false, &[1])]);
            d.thread_commits = [("T_1".to_owned(), None)].into();
            c.record_pr_detail(200, d).await.unwrap();
            c.path().to_owned()
        };
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(UNDO_58).unwrap();
        conn.execute_batch(UNDO_57).unwrap();
        conn.execute_batch(
            "DROP TABLE version_compare_files; DROP TABLE version_compares;
         DROP TABLE pr_version_reviews; DROP TABLE pr_timeline_events;
             DROP TABLE pr_version_reads;
             DROP TABLE commit_files; DROP TABLE commit_file_lists;
             DROP TABLE pr_commit_list_commits; DROP TABLE pr_commit_lists;
             ALTER TABLE review_threads DROP COLUMN commit_oid;
             ALTER TABLE review_threads DROP COLUMN commit_known;
             PRAGMA user_version = 41;",
        )
        .unwrap();
        drop(conn);
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let d = stored(&c).await;
        assert_eq!(d.threads.len(), 1);
        assert_eq!(d.thread_commits.get("T_1"), None, "not known");
    }
    /// NEX-233: what a read with versions tells, as `Facts`: a force push
    /// from `1` to `a`, a base change, and one review on `a`.
    fn version_facts(force_pushes: usize) -> crate::xray::versions::Facts {
        use crate::xray::versions::{
            CiState, EventKind, Facts, Review, ReviewState, TimelineEvent,
        };
        let mut events: Vec<TimelineEvent> = (0..force_pushes)
            .map(|i| TimelineEvent {
                id: format!("HRFPE_{i}"),
                kind: EventKind::HeadForcePush,
                at_ms: 200 + i as i64,
                actor: Some("lena".into()),
                before: Some(oid('1')),
                before_headline: Some("first try".into()),
                before_ci: Some(CiState::Pending),
                after: (i + 1 == force_pushes).then(|| oid('a')),
                after_ci: None,
                from_ref: None,
                to_ref: None,
                automatic: false,
            })
            .collect();
        events.push(TimelineEvent {
            id: "BRCE_1".into(),
            kind: EventKind::BaseChange,
            at_ms: 250,
            actor: Some("lena".into()),
            before: None,
            before_headline: None,
            before_ci: None,
            after: None,
            after_ci: None,
            from_ref: Some("main".into()),
            to_ref: Some("hook-impl".into()),
            automatic: false,
        });
        // GitHub moves the PR back when `hook-impl` merges (NEX-428).
        events.push(TimelineEvent {
            id: "ABCSE_1".into(),
            kind: EventKind::BaseChange,
            at_ms: 260,
            actor: None,
            before: None,
            before_headline: None,
            before_ci: None,
            after: None,
            after_ci: None,
            from_ref: Some("hook-impl".into()),
            to_ref: Some("main".into()),
            automatic: true,
        });
        Facts {
            base_oid: oid('0'),
            base_ref: None,
            opened_at_ms: 100,
            events_listed: events.len() as u64,
            events_total: events.len() as u64,
            events,
            reviews: vec![Review {
                id: "PRR_1".into(),
                author: Some("ann".into()),
                state: ReviewState::ChangesRequested,
                submitted_at_ms: Some(300),
                commit: Some(oid('a')),
            }],
            reviews_listed: 2,
            reviews_total: 2,
        }
    }

    fn with_facts(mut l: CommitList, force_pushes: usize) -> CommitList {
        use crate::xray::versions::{CiState, CommitFacts};
        let parents: Vec<String> = std::iter::once(oid('0'))
            .chain(l.commits.iter().map(|c| c.oid.clone()))
            .collect();
        for (i, c) in l.commits.iter_mut().enumerate() {
            c.facts = Some(CommitFacts {
                ci: (i == 0).then_some(CiState::Success),
                parent_count: 1,
                first_parent: Some(parents[i].clone()),
            });
        }
        l.versions = Some(version_facts(force_pushes));
        l
    }

    /// NEX-346: the tree's read gives each version's step from the one
    /// before it, from the stored compare of their two heads only.
    #[tokio::test]
    async fn a_read_gives_each_versions_step_from_stored_compares() {
        use crate::xray::compare::{Compare, CompareFile, How, Lines, Step};
        let (_dir, cache) = seeded("xray-steps").await;
        let read = with_facts(list(&['a', 'b'], 2, 1_000), 1);
        assert!(cache.record_pr_commits(id(1, 1), read).await.unwrap());
        let stored = cache.xray(id(1, 1)).await.unwrap();
        let v = stored.versions.unwrap();
        assert_eq!(v.previous(1), Some(0));
        assert_eq!(v.previous(2), None, "a group has no number");
        let (h1, h2) = (
            v.versions[0].head.clone().unwrap(),
            v.versions[1].head.clone().unwrap(),
        );
        assert!(stored.steps.is_empty(), "not compared");
        // A new base where only the base changed a file: a rebase only.
        let c = Compare {
            a: h1.clone(),
            b: h2.clone(),
            base_oid: oid('f'),
            a_base: Some(oid('0')),
            b_base: Some(oid('8')),
            how: How::NewBase,
            files: vec![CompareFile {
                path: "a.rs".into(),
                previous_path: None,
                status: crate::diff::FileStatus::Modified,
                dir: false,
                a_blob: Some(oid('1')),
                b_blob: Some(oid('2')),
                lines: Lines::NotCounted,
                from_base: Some(true),
            }],
            complete: true,
            fetched_at_ms: 2_000,
            own_complete: Some(true),
        };
        assert!(
            cache
                .record_version_compare(id(1, 1), c.clone())
                .await
                .unwrap()
        );
        // A compare of other heads is not a step.
        let mut other = c;
        other.a = oid('c');
        other.fetched_at_ms = 3_000;
        assert!(cache.record_version_compare(id(1, 1), other).await.unwrap());
        let stored = cache.xray(id(1, 1)).await.unwrap();
        assert_eq!(
            stored.steps.into_iter().collect::<Vec<_>>(),
            [((h1, h2), Step::RebaseOnly)]
        );
    }

    /// The versions part of a read goes with its list, reads back the
    /// same, and builds the versions; a newer read without it leaves
    /// none behind.
    #[tokio::test]
    async fn versions_go_with_the_list() {
        use crate::xray::versions::Commits;
        let (_dir, cache) = seeded("xray-versions").await;
        let read = with_facts(list(&['a', 'b'], 2, 1_000), 1);
        assert!(
            cache
                .record_pr_commits(id(1, 1), read.clone())
                .await
                .unwrap()
        );
        let stored = cache.xray(id(1, 1)).await.unwrap();
        assert_eq!(stored.commits.as_ref(), Some(&read));
        let v = stored.versions.unwrap();
        let shape: Vec<(Option<u32>, Commits)> = v
            .versions
            .iter()
            .map(|x| (x.number, x.commits.clone()))
            .collect();
        assert_eq!(
            shape,
            [
                (Some(1), Commits::NotListed),
                (Some(2), Commits::Listed(0..1)),
                (None, Commits::Listed(1..2)),
            ]
        );
        assert_eq!(v.versions[1].reviews, [0]);
        assert_eq!(v.force_pushes, 1);

        let plain = list(&['a', 'b'], 2, 2_000);
        assert!(cache.record_pr_commits(id(1, 1), plain).await.unwrap());
        let stored = cache.xray(id(1, 1)).await.unwrap();
        assert_eq!(stored.versions, None);
        let conn = Connection::open(cache.path()).unwrap();
        let rows: i64 = conn
            .query_row(
                "SELECT (SELECT count(*) FROM pr_timeline_events)
                      + (SELECT count(*) FROM pr_version_reviews)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0, "no rows of the old read");
    }

    /// A timeline never loses a force push: a newer read with fewer than
    /// the stored one came from an older copy and stores nothing, for a
    /// day from the first refusal.
    #[tokio::test]
    async fn a_read_with_fewer_force_pushes_is_refused() {
        let (_dir, cache) = seeded("xray-fewer-pushes").await;
        let two = with_facts(list(&['a', 'b'], 2, 1_000), 2);
        assert!(
            cache
                .record_pr_commits(id(1, 1), two.clone())
                .await
                .unwrap()
        );
        let one = with_facts(list(&['a', 'b', 'c'], 3, 2_000), 1);
        assert!(!cache.record_pr_commits(id(1, 1), one).await.unwrap());
        let stored = cache.xray(id(1, 1)).await.unwrap();
        assert_eq!(stored.commits, Some(two.clone()));
        // Quick reads of the same old copy (an agent polling `--sync`)
        // stay refused; a read older by its fetch start does not count.
        for at in [3_000, 4_000, 5_000, 6_000] {
            let again = with_facts(list(&['a', 'b', 'c'], 3, at), 1);
            assert!(!cache.record_pr_commits(id(1, 1), again).await.unwrap());
        }
        assert_eq!(cache.xray(id(1, 1)).await.unwrap().commits, Some(two));
        // So that no answer stays for good, a read a day after the first
        // refusal is stored.
        let day = 24 * 60 * 60 * 1000;
        let late = with_facts(list(&['a', 'b', 'c'], 3, 2_000 + day), 1);
        assert!(
            cache
                .record_pr_commits(id(1, 1), late.clone())
                .await
                .unwrap()
        );
        assert_eq!(cache.xray(id(1, 1)).await.unwrap().commits, Some(late));
        // An older read never starts the day.
        let two = with_facts(list(&['a', 'b', 'c', 'd'], 4, 3 * day), 2);
        assert!(cache.record_pr_commits(id(1, 1), two).await.unwrap());
        let older = with_facts(list(&['a', 'b', 'c', 'd'], 4, 3 * day - 1_000), 1);
        assert!(!cache.record_pr_commits(id(1, 1), older).await.unwrap());
        let conn = Connection::open(cache.path()).unwrap();
        let since: Option<i64> = conn
            .query_row("SELECT refused_since_ms FROM pr_version_reads", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(since, None, "an older read is no refusal");
    }

    /// NEX-239: GitHub lists the commits on the head that are not on the
    /// base. A new base (a retarget, a lower layer merged into the base)
    /// can make the list shorter under the same head: the newer read
    /// wins. For the same head and base, a shorter read is an old copy.
    #[tokio::test]
    async fn a_shorter_list_for_the_same_head_needs_a_new_base() {
        let (_dir, cache) = seeded("xray-new-base").await;
        let on_base = |cs: &[char], at: i64, base: char| {
            let mut l = with_facts(list(cs, cs.len() as u64, at), 0);
            l.versions.as_mut().unwrap().base_oid = oid(base);
            l
        };
        let long = on_base(&['a', 'b', 'c'], 1_000, '0');
        assert!(
            cache
                .record_pr_commits(id(1, 1), long.clone())
                .await
                .unwrap()
        );
        let copy = on_base(&['a', 'c'], 2_000, '0');
        assert!(!cache.record_pr_commits(id(1, 1), copy).await.unwrap());
        assert_eq!(cache.xray(id(1, 1)).await.unwrap().commits, Some(long));

        let moved = on_base(&['a', 'c'], 3_000, 'b');
        assert!(
            cache
                .record_pr_commits(id(1, 1), moved.clone())
                .await
                .unwrap()
        );
        let stored = cache.xray(id(1, 1)).await.unwrap();
        assert_eq!(stored.commits, Some(moved.clone()));
        assert_eq!(stored.versions.unwrap().facts.base_oid, oid('b'));
        // The rule holds for the new base too.
        let copy = on_base(&['c'], 4_000, 'b');
        assert!(!cache.record_pr_commits(id(1, 1), copy).await.unwrap());
        assert_eq!(cache.xray(id(1, 1)).await.unwrap().commits, Some(moved));

        // A list stored before NEX-233 has no base: a read that knows its
        // base is newer news.
        let (_dir, cache) = seeded("xray-new-base-unknown").await;
        let old = list(&['a', 'b', 'c'], 3, 1_000);
        assert!(cache.record_pr_commits(id(1, 1), old).await.unwrap());
        let known = on_base(&['a', 'c'], 2_000, 'b');
        assert!(
            cache
                .record_pr_commits(id(1, 1), known.clone())
                .await
                .unwrap()
        );
        assert_eq!(cache.xray(id(1, 1)).await.unwrap().commits, Some(known));
    }

    /// The schema refuses version rows the code must never write.
    #[tokio::test]
    async fn the_schema_refuses_bad_version_rows() {
        let (_dir, cache) = seeded("xray-versions-schema").await;
        let read = with_facts(list(&['a', 'b'], 2, 1_000), 1);
        cache.record_pr_commits(id(1, 1), read).await.unwrap();
        let conn = Connection::open(cache.path()).unwrap();
        for bad in [
            "UPDATE pr_commit_list_commits SET ci_state = 'GREEN'",
            "UPDATE pr_commit_list_commits SET facts_known = 0",
            "UPDATE pr_commit_list_commits SET first_parent = 'HEAD'",
            "UPDATE pr_version_reads SET reviews_total = 1",
            "UPDATE pr_version_reads SET events_total = 0",
            "UPDATE pr_timeline_events SET before_oid = (SELECT oid FROM pr_commit_list_commits LIMIT 1)
             WHERE kind = 'base_change'",
            "UPDATE pr_timeline_events SET kind = 'push'",
            "UPDATE pr_timeline_events SET from_ref = 'main' WHERE kind = 'head_force_push'",
            "UPDATE pr_timeline_events SET to_ref = 'main' WHERE kind = 'head_force_push'",
            "UPDATE pr_timeline_events SET to_ref = '' WHERE kind = 'base_change'",
            "UPDATE pr_timeline_events SET automatic = 1 WHERE kind = 'head_force_push'",
            "UPDATE pr_timeline_events SET automatic = 2 WHERE kind = 'base_change'",
            "UPDATE pr_timeline_events SET before_oid = NULL WHERE kind = 'head_force_push'",
            "UPDATE pr_version_reviews SET state = 'PENDING'",
            "UPDATE pr_version_reviews SET commit_oid = 'x'",
        ] {
            assert!(conn.execute_batch(bad).is_err(), "{bad}");
        }
    }

    /// NEX-401, NEX-428: a base change keeps the branch names GitHub
    /// gave, and whether GitHub made it itself. One stored before step
    /// 76 (always by hand: ngt did not ask for the other) has no names
    /// after the upgrade: not known, never a name made up; the next read
    /// of the commits stores them.
    #[tokio::test]
    async fn a_base_change_keeps_its_branch_names() {
        let base_changes = |c: &Cache| {
            let c = c.clone();
            async move {
                let stored = c.xray(id(1, 1)).await.unwrap();
                stored
                    .versions
                    .unwrap()
                    .facts
                    .events
                    .into_iter()
                    .filter(|e| e.kind == crate::xray::versions::EventKind::BaseChange)
                    .map(|e| (e.from_ref, e.to_ref, e.automatic))
                    .collect::<Vec<_>>()
            }
        };
        let named = |a: &str, b: &str, auto| (Some(a.to_owned()), Some(b.to_owned()), auto);
        let dir = Dir::new("xray-base-names");
        let path = {
            let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            c.record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
                .await
                .unwrap();
            c.record_pr_commits(id(1, 1), with_facts(list(&['a', 'b'], 2, 1_000), 1))
                .await
                .unwrap();
            assert_eq!(
                base_changes(&c).await,
                [
                    named("main", "hook-impl", false),
                    named("hook-impl", "main", true)
                ]
            );
            c.path().to_owned()
        };
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(UNDO_77).unwrap();
        conn.execute_batch(
            "DELETE FROM pr_timeline_events WHERE automatic = 1;
             ALTER TABLE pr_timeline_events DROP COLUMN automatic;
             ALTER TABLE pr_timeline_events DROP COLUMN to_ref;
             ALTER TABLE pr_timeline_events DROP COLUMN from_ref;
             PRAGMA user_version = 75;",
        )
        .unwrap();
        drop(conn);
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        assert_eq!(base_changes(&c).await, [(None, None, false)]);
    }

    /// The base branches of NEX-427's reads: `B_1` goes from the first to
    /// the second, `B_2` from the second to the third.
    const BRANCHES: [&str; 3] = ["main", "hook-impl", "release"];

    /// NEX-427: a list read with its timeline: the commits `cs` (the
    /// last is the head) of `total`, on base commit `base.0` of branch
    /// `base.1`, with the events `events` (`B_n`: a base change from
    /// `BRANCHES[n - 1]` to `BRANCHES[n]`, `F…`: a head force push, `R…`:
    /// a force push of the base), all of them listed.
    fn retarget_read(
        cs: &[char],
        total: u64,
        at: i64,
        (base, branch): (char, &str),
        events: &[&str],
    ) -> CommitList {
        use crate::xray::versions::{EventKind, Facts, TimelineEvent};
        let events: Vec<TimelineEvent> = events
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let base = id.starts_with('B');
                TimelineEvent {
                    id: (*id).to_owned(),
                    kind: match id.as_bytes()[0] {
                        b'B' => EventKind::BaseChange,
                        b'R' => EventKind::BaseForcePush,
                        _ => EventKind::HeadForcePush,
                    },
                    at_ms: 200 + i as i64,
                    actor: Some("lena".into()),
                    before: (!base).then(|| oid('9')),
                    before_headline: None,
                    before_ci: None,
                    after: (!base).then(|| oid(*cs.last().unwrap())),
                    after_ci: None,
                    from_ref: base.then(|| branch_of(id, 1).into()),
                    to_ref: base.then(|| branch_of(id, 0).into()),
                    automatic: false,
                }
            })
            .collect();
        let mut l = list(cs, total, at);
        l.versions = Some(Facts {
            base_oid: oid(base),
            base_ref: Some(branch.into()),
            opened_at_ms: 100,
            events_listed: events.len() as u64,
            events_total: events.len() as u64,
            events,
            reviews: vec![],
            reviews_listed: 0,
            reviews_total: 0,
        });
        l
    }

    /// The branch base change `B_n` goes to (`back` 0) or from (1).
    fn branch_of(id: &str, back: usize) -> &'static str {
        let n: usize = id[2..].parse().unwrap();
        BRANCHES[n - back]
    }

    fn left_of(stored: &crate::xray::Stored) -> Vec<(String, Vec<String>)> {
        stored
            .left
            .iter()
            .map(|(e, oids)| (e.clone(), oids.clone()))
            .collect()
    }

    /// NEX-427: when a base change is the only news between two whole
    /// reads under one head, the commits the first list held and the
    /// second lacks left the PR with it (j178/prek#3014: 3c85595 left
    /// when the base changed from `main` to `hook-impl`). The store keeps
    /// them after the list is replaced again, also by a cut or a
    /// force-pushed read, and a later read never rewrites them. A base
    /// change that took no commit is stored with none: known, not
    /// unknown.
    #[tokio::test]
    async fn a_base_change_keeps_the_commits_that_left() {
        let (_dir, cache) = seeded("xray-left").await;
        let before = retarget_read(&['a', 'b', 'c', 'd'], 4, 1_000, ('0', "main"), &["F_1"]);
        assert!(cache.record_pr_commits(id(1, 1), before).await.unwrap());
        assert_eq!(left_of(&cache.xray(id(1, 1)).await.unwrap()), []);
        let after = retarget_read(&['a', 'd'], 2, 2_000, ('1', "hook-impl"), &["F_1", "B_1"]);
        assert!(cache.record_pr_commits(id(1, 1), after).await.unwrap());
        let known = vec![("B_1".to_owned(), vec![oid('b'), oid('c')])];
        assert_eq!(left_of(&cache.xray(id(1, 1)).await.unwrap()), known);

        // The same answer again, a cut read, and a force push: the list
        // is replaced, what left stays.
        let again = retarget_read(&['a', 'd'], 2, 3_000, ('1', "hook-impl"), &["F_1", "B_1"]);
        assert!(cache.record_pr_commits(id(1, 1), again).await.unwrap());
        let cut = retarget_read(&['a', 'd'], 5, 4_000, ('1', "hook-impl"), &["F_1", "B_1"]);
        assert!(cache.record_pr_commits(id(1, 1), cut).await.unwrap());
        let pushed = retarget_read(
            &['a', 'e'],
            2,
            5_000,
            ('1', "hook-impl"),
            &["F_1", "B_1", "F_2"],
        );
        assert!(cache.record_pr_commits(id(1, 1), pushed).await.unwrap());
        assert_eq!(left_of(&cache.xray(id(1, 1)).await.unwrap()), known);

        // A second base change that took no commit: none left.
        let none = retarget_read(
            &['a', 'e'],
            2,
            6_000,
            ('2', "release"),
            &["F_1", "B_1", "F_2", "B_2"],
        );
        assert!(cache.record_pr_commits(id(1, 1), none).await.unwrap());
        let mut both = known.clone();
        both.push(("B_2".to_owned(), vec![]));
        assert_eq!(left_of(&cache.xray(id(1, 1)).await.unwrap()), both);
    }

    /// NEX-427: without a whole list from just before the base change,
    /// under the same head and on the old base, which commits left is
    /// not known: the store keeps nothing for it, never "none".
    #[tokio::test]
    async fn which_commits_left_is_not_known_without_a_whole_list_from_before() {
        let after = || retarget_read(&['a', 'd'], 2, 2_000, ('1', "hook-impl"), &["B_1"]);
        let cases: Vec<(&str, Option<CommitList>, CommitList)> = vec![
            // The base changed before the first read.
            ("xray-left-first", None, after()),
            // GitHub cut the list before (2 of 5): a commit not listed may
            // still be in the PR.
            (
                "xray-left-cut-before",
                Some(retarget_read(
                    &['a', 'b', 'd'],
                    5,
                    1_000,
                    ('0', "main"),
                    &[],
                )),
                after(),
            ),
            // The list after is cut.
            (
                "xray-left-cut-after",
                Some(retarget_read(
                    &['a', 'b', 'd'],
                    3,
                    1_000,
                    ('0', "main"),
                    &[],
                )),
                retarget_read(&['a', 'd'], 3, 2_000, ('1', "hook-impl"), &["B_1"]),
            ),
            // A force push with the base change: a new head.
            (
                "xray-left-force-push",
                Some(retarget_read(
                    &['a', 'b', 'd'],
                    3,
                    1_000,
                    ('0', "main"),
                    &[],
                )),
                retarget_read(&['a', 'e'], 2, 2_000, ('1', "hook-impl"), &["F_1", "B_1"]),
            ),
            // A push with the base change: a new head, no force push.
            (
                "xray-left-push",
                Some(retarget_read(
                    &['a', 'b', 'd'],
                    3,
                    1_000,
                    ('0', "main"),
                    &[],
                )),
                retarget_read(&['a', 'd', 'e'], 3, 2_000, ('1', "hook-impl"), &["B_1"]),
            ),
            // The base was force-pushed since the list before; its base
            // change is older.
            (
                "xray-left-base-force-push",
                Some(retarget_read(
                    &['a', 'b', 'd'],
                    3,
                    1_000,
                    ('1', "hook-impl"),
                    &["B_1"],
                )),
                retarget_read(&['a', 'd'], 2, 2_000, ('2', "hook-impl"), &["B_1", "R_1"]),
            ),
            // The list before was read just after the base change, on
            // the new branch, before GitHub listed the event; then that
            // branch took b in (review of #618). The bases differ and
            // the event is new, but b did not leave with the change.
            (
                "xray-left-base-moved",
                Some(retarget_read(
                    &['a', 'b', 'd'],
                    3,
                    1_000,
                    ('1', "hook-impl"),
                    &[],
                )),
                retarget_read(&['a', 'd'], 2, 2_000, ('2', "hook-impl"), &["B_1"]),
            ),
            // The read after is on another branch than the change names.
            (
                "xray-left-other-branch",
                Some(retarget_read(
                    &['a', 'b', 'd'],
                    3,
                    1_000,
                    ('0', "main"),
                    &[],
                )),
                retarget_read(&['a', 'd'], 2, 2_000, ('2', "release"), &["B_1"]),
            ),
            // The branch of the read before is not known (stored before
            // step 82, or GitHub gave none).
            (
                "xray-left-no-branch",
                Some({
                    let mut l = retarget_read(&['a', 'b', 'd'], 3, 1_000, ('0', "main"), &[]);
                    l.versions.as_mut().unwrap().base_ref = None;
                    l
                }),
                after(),
            ),
            // No branch names at all: an event GitHub gave none for, and
            // reads with none. Two unknowns are not a match.
            (
                "xray-left-no-names",
                Some({
                    let mut l = retarget_read(&['a', 'b', 'd'], 3, 1_000, ('0', "main"), &[]);
                    l.versions.as_mut().unwrap().base_ref = None;
                    l
                }),
                {
                    let mut l = after();
                    let v = l.versions.as_mut().unwrap();
                    v.base_ref = None;
                    v.events[0].from_ref = None;
                    v.events[0].to_ref = None;
                    l
                },
            ),
            // The list before was read after the base change, before
            // GitHub listed the event: the same base.
            (
                "xray-left-same-base",
                Some(retarget_read(
                    &['a', 'd'],
                    2,
                    1_000,
                    ('1', "hook-impl"),
                    &[],
                )),
                after(),
            ),
            // Two base changes since the list before.
            (
                "xray-left-two-changes",
                Some(retarget_read(
                    &['a', 'b', 'd'],
                    3,
                    1_000,
                    ('0', "main"),
                    &[],
                )),
                retarget_read(&['a', 'd'], 2, 2_000, ('1', "hook-impl"), &["B_1", "B_2"]),
            ),
            // The read before listed only some of its events.
            (
                "xray-left-events-cut",
                Some({
                    let mut l = retarget_read(&['a', 'b', 'd'], 3, 1_000, ('0', "main"), &[]);
                    l.versions.as_mut().unwrap().events_total = 1;
                    l
                }),
                after(),
            ),
            // The read after listed only some of its events.
            (
                "xray-left-events-cut-after",
                Some(retarget_read(
                    &['a', 'b', 'd'],
                    3,
                    1_000,
                    ('0', "main"),
                    &[],
                )),
                {
                    let mut l = after();
                    l.versions.as_mut().unwrap().events_total = 2;
                    l
                },
            ),
            // A list stored before ngt read versions.
            (
                "xray-left-no-versions",
                Some(list(&['a', 'b', 'd'], 3, 1_000)),
                after(),
            ),
        ];
        for (name, before, after) in cases {
            let (_dir, cache) = seeded(name).await;
            if let Some(before) = before {
                assert!(cache.record_pr_commits(id(1, 1), before).await.unwrap());
            }
            assert!(
                cache.record_pr_commits(id(1, 1), after).await.unwrap(),
                "{name}"
            );
            let stored = cache.xray(id(1, 1)).await.unwrap();
            assert_eq!(left_of(&stored), [], "{name}");
        }
    }

    /// NEX-427: the schema refuses rows of commits that left that the
    /// code must never write, and keeps what it stored.
    #[tokio::test]
    async fn the_schema_refuses_bad_rows_of_commits_that_left() {
        let (_dir, cache) = seeded("xray-left-schema").await;
        let before = retarget_read(&['a', 'b', 'd'], 3, 1_000, ('0', "main"), &[]);
        assert!(cache.record_pr_commits(id(1, 1), before).await.unwrap());
        let after = retarget_read(&['a', 'd'], 2, 2_000, ('1', "hook-impl"), &["B_1"]);
        assert!(cache.record_pr_commits(id(1, 1), after).await.unwrap());
        let conn = Connection::open(cache.path()).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        let o = oid('f');
        for bad in [
            "UPDATE pr_base_change_reads SET fetched_at_ms = 3000".to_owned(),
            "UPDATE pr_base_change_left SET position = 5".to_owned(),
            "UPDATE pr_base_change_reads SET head_oid = 'HEAD'".to_owned(),
            "UPDATE pr_version_reads SET base_ref = ''".to_owned(),
            format!(
                "INSERT INTO pr_base_change_reads VALUES
                 ((SELECT pk FROM pull_requests), 'B_2', '{o}', '{o}', '{}', 0)",
                oid('e')
            ),
            format!(
                "INSERT INTO pr_base_change_reads VALUES
                 ((SELECT pk FROM pull_requests), 'B_2', '{o}', '{o}', '{o}', 1)"
            ),
            format!(
                "INSERT INTO pr_base_change_reads VALUES
                 ((SELECT pk FROM pull_requests), '', '{o}', '{o}', '{}', 1)",
                oid('e')
            ),
            format!("INSERT INTO pr_base_change_left VALUES ((SELECT pk FROM pull_requests), 'B_9', 0, '{o}')"),
            "INSERT INTO pr_base_change_left VALUES ((SELECT pk FROM pull_requests), 'B_1', 1, 'x')"
                .to_owned(),
            format!(
                "INSERT INTO pr_base_change_left VALUES ((SELECT pk FROM pull_requests), 'B_1', 1, '{}')",
                oid('b')
            ),
            format!("INSERT INTO pr_base_change_left VALUES ((SELECT pk FROM pull_requests), 'B_1', -1, '{o}')"),
        ] {
            assert!(conn.execute_batch(&bad).is_err(), "{bad}");
        }
        drop(conn);
        let stored = cache.xray(id(1, 1)).await.unwrap();
        assert_eq!(left_of(&stored), [("B_1".to_owned(), vec![oid('b')])]);
    }

    /// Step 82 (NEX-427) upgrades a cache in place: a stored list keeps
    /// its rows, its base changes have no commits that left (not known),
    /// and its base branch is not known. So the first base change after
    /// the upgrade is not known either; that read stores its branch, and
    /// the next base change is known.
    #[tokio::test]
    async fn step_82_upgrades_in_place() {
        let dir = Dir::new("xray-left-upgrade");
        let path = {
            let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            c.record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
                .await
                .unwrap();
            let before = retarget_read(&['a', 'b', 'd'], 3, 1_000, ('0', "main"), &[]);
            assert!(c.record_pr_commits(id(1, 1), before).await.unwrap());
            c.path().to_owned()
        };
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(UNDO_82).unwrap();
        conn.execute_batch("PRAGMA user_version = 81;").unwrap();
        drop(conn);
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let stored = c.xray(id(1, 1)).await.unwrap();
        assert_eq!(stored.commits.unwrap().total, 3);
        assert_eq!(stored.versions.unwrap().facts.base_ref, None);
        assert_eq!(left_of(&c.xray(id(1, 1)).await.unwrap()), []);
        let after = retarget_read(&['a', 'd'], 2, 2_000, ('1', "hook-impl"), &["B_1"]);
        assert!(c.record_pr_commits(id(1, 1), after).await.unwrap());
        assert_eq!(left_of(&c.xray(id(1, 1)).await.unwrap()), []);
        let next = retarget_read(&['d'], 1, 3_000, ('2', "release"), &["B_1", "B_2"]);
        assert!(c.record_pr_commits(id(1, 1), next).await.unwrap());
        assert_eq!(
            left_of(&c.xray(id(1, 1)).await.unwrap()),
            [("B_2".to_owned(), vec![oid('a')])]
        );
    }

    /// A list stored before step 43 has no versions after the upgrade:
    /// the tree shows it flat and says the versions are not read.
    #[tokio::test]
    async fn a_list_from_before_the_step_has_no_versions() {
        let dir = Dir::new("xray-versions-upgrade");
        let path = {
            let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            c.record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
                .await
                .unwrap();
            c.record_pr_commits(id(1, 1), with_facts(list(&['a', 'b'], 2, 1_000), 1))
                .await
                .unwrap();
            c.path().to_owned()
        };
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(UNDO_58).unwrap();
        conn.execute_batch(UNDO_57).unwrap();
        conn.execute_batch(
            "DROP TABLE version_compare_files; DROP TABLE version_compares;
         DROP TABLE pr_version_reviews; DROP TABLE pr_timeline_events;
             DROP TABLE pr_version_reads;
             ALTER TABLE pr_commit_list_commits DROP COLUMN first_parent;
             ALTER TABLE pr_commit_list_commits DROP COLUMN parent_count;
             ALTER TABLE pr_commit_list_commits DROP COLUMN ci_state;
             ALTER TABLE pr_commit_list_commits DROP COLUMN facts_known;
             PRAGMA user_version = 42;",
        )
        .unwrap();
        drop(conn);
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let stored = c.xray(id(1, 1)).await.unwrap();
        assert_eq!(stored.versions, None);
        let l = stored.commits.unwrap();
        assert_eq!(l.versions, None);
        assert!(l.commits.iter().all(|c| c.facts.is_none()), "not known");
    }

    /// A branch in the PR's repo: the stored pushes inside the window the
    /// store holds whole set the boundaries, and my review marks what is
    /// new. A push before that window, or another branch's, says nothing.
    #[tokio::test]
    async fn stored_pushes_of_the_branch_set_boundaries() {
        use crate::events::{EventRecord, RepoEvents};
        use crate::xray::versions::{Commits, How};
        let (_dir, cache) = seeded("xray-branch-pushes").await;
        let mut d = detail(vec![], vec![]);
        let mut p = with_ci(pr(1, 1, "a", 10), None, None);
        if let Some(details) = p.details.as_mut() {
            details.head_ref = Some("feature".into());
            details.my_review = Some(Some(crate::review::ReviewedAt {
                commit_oid: oid('b'),
                submitted_at_ms: 1_500,
            }));
        }
        d.pr = p;
        cache.record_pr_detail(200, d).await.unwrap();
        let ev =
            |id: u64, kind: &str, git_ref: &str, before: char, after: char, at: i64| EventRecord {
                key: format!("activity:{id}"),
                repo_db_id: 1,
                kind: kind.into(),
                git_ref: git_ref.into(),
                before_oid: Some(oid(before)),
                after_oid: Some(oid(after)),
                actor_login: Some("sam".into()),
                actor_db_id: Some(7),
                actor_kind: ngt_proto::AuthorKind::Unknown,
                occurred_at: "2026-10-21T10:00:00Z".into(),
                occurred_at_ms: at,
            };
        let events = vec![
            ev(4, "push", "refs/heads/other", 'b', 'c', 1_500),
            ev(3, "push", "refs/heads/feature", 'b', 'c', 2_000),
            // Before the window the store holds whole: pushes may be
            // missing after it, so it never names the opened state.
            ev(1, "push", "refs/heads/feature", '0', 'a', 500),
        ];
        let run = RepoEvents {
            repo_db_id: 1,
            events,
            etag: None,
            complete_since_ms: Some(950),
            not_modified: false,
            older_cursor: None,
        };
        cache.record_repo_events(run, 2_200, 2_200).await.unwrap();
        let mut l = with_facts(list(&['a', 'b', 'c'], 3, 3_000), 0);
        if let Some(v) = l.versions.as_mut() {
            v.events.clear();
            v.events_listed = 0;
            v.events_total = 0;
            v.opened_at_ms = 1_000;
        }
        cache.record_pr_commits(id(1, 1), l).await.unwrap();
        let v = cache.xray(id(1, 1)).await.unwrap().versions.unwrap();
        type Row = (Option<u32>, How, Commits, Option<bool>, bool);
        let shape: Vec<Row> = v
            .versions
            .iter()
            .map(|x| (x.number, x.how, x.commits.clone(), x.new, x.mine))
            .collect();
        assert_eq!(
            shape,
            [
                (
                    Some(1),
                    How::Opened,
                    Commits::Listed(0..2),
                    Some(false),
                    true
                ),
                (Some(2), How::Push, Commits::Listed(2..3), Some(true), false),
            ]
        );
        assert_eq!(v.versions[1].pusher.as_deref(), Some("sam"));
        assert_eq!(v.versions[1].pushed_at_ms, Some(2_000));
    }

    mod compare {
        use super::*;
        use crate::xray::compare::{Compare, CompareFile, How, Lines, Own, Size};

        /// The PR's own change after a new base (NEX-247).
        fn own(now: (u64, u64), was: (u64, u64)) -> Lines {
            Lines::Own(Own {
                now: Size {
                    additions: now.0,
                    deletions: now.1,
                },
                was: Size {
                    additions: was.0,
                    deletions: was.1,
                },
            })
        }

        fn o(c: char) -> String {
            c.to_string().repeat(40)
        }

        fn file(path: &str, lines: Lines, from_base: Option<bool>) -> CompareFile {
            CompareFile {
                path: path.into(),
                previous_path: None,
                status: crate::diff::FileStatus::Modified,
                dir: false,
                a_blob: Some(o('1')),
                b_blob: Some(o('2')),
                lines,
                from_base,
            }
        }

        fn compare(how: How, at: i64, files: Vec<CompareFile>) -> Compare {
            let (a_base, b_base) = match how {
                How::Pushed | How::Rewritten => (Some(o('0')), Some(o('0'))),
                How::NewBase => (Some(o('0')), Some(o('9'))),
                How::BaseNotKnown => (Some(o('0')), None),
            };
            Compare {
                a: o('a'),
                b: o('b'),
                base_oid: o('f'),
                a_base,
                b_base,
                how,
                files,
                complete: true,
                fetched_at_ms: at,
                own_complete: (how == How::NewBase).then_some(true),
            }
        }

        /// A compare round-trips whole; an older read never replaces it,
        /// a newer one does; another account's PR or a PR not stored
        /// stores nothing; a deleted PR takes its compares along.
        #[tokio::test]
        async fn a_compare_is_stored_whole_and_replaced_only_by_newer_news() {
            let (_dir, cache) = seeded("xray-compare").await;
            let counted = Lines::Counted {
                additions: 3,
                deletions: 1,
            };
            let mut dir_row = file("docs", Lines::NotCounted, None);
            dir_row.dir = true;
            dir_row.a_blob = None;
            let c = compare(
                How::Rewritten,
                1_000,
                vec![
                    file("a.rs", counted, None),
                    file("b.png", Lines::Binary, None),
                    file("c.rs", Lines::NotCounted, None),
                    dir_row,
                ],
            );
            assert!(
                cache
                    .record_version_compare(id(1, 1), c.clone())
                    .await
                    .unwrap()
            );
            let get = || cache.version_compare(id(1, 1), o('a'), o('b'));
            assert_eq!(get().await.unwrap(), Some(c.clone()));
            assert_eq!(
                cache
                    .version_compare(id(1, 1), o('b'), o('a'))
                    .await
                    .unwrap(),
                None,
                "a compare has a direction"
            );
            let older = compare(How::Rewritten, 500, vec![]);
            assert!(!cache.record_version_compare(id(1, 1), older).await.unwrap());
            assert_eq!(get().await.unwrap(), Some(c));
            let newer = compare(
                How::NewBase,
                2_000,
                vec![file("a.rs", Lines::NotCounted, Some(true))],
            );
            assert!(
                cache
                    .record_version_compare(id(1, 1), newer.clone())
                    .await
                    .unwrap()
            );
            assert_eq!(get().await.unwrap(), Some(newer.clone()));
            assert!(
                !cache
                    .record_version_compare(id(1, 9), newer.clone())
                    .await
                    .unwrap()
            );
            let mut other = id(1, 1);
            other.host = ngt_proto::Host::parse("ghe.example.com").unwrap();
            assert!(!cache.record_version_compare(other, newer).await.unwrap());
            let conn = Connection::open(cache.path()).unwrap();
            conn.execute_batch("PRAGMA foreign_keys = ON; DELETE FROM pull_requests;")
                .unwrap();
            let left: i64 = conn
                .query_row(
                    "SELECT (SELECT count(*) FROM version_compares)
                          + (SELECT count(*) FROM version_compare_files)",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(left, 0);
        }

        /// Counts fill only a file not counted yet that is still the file
        /// counted: a count for a compare read again meanwhile, or for a
        /// file counted already, changes nothing.
        #[tokio::test]
        async fn counts_only_fill_files_not_counted() {
            let (_dir, cache) = seeded("xray-compare-counts").await;
            let c = compare(
                How::Rewritten,
                1_000,
                vec![
                    file("a.rs", Lines::NotCounted, None),
                    file("b.rs", Lines::Binary, None),
                    file("c.rs", Lines::NotCounted, None),
                ],
            );
            cache
                .record_version_compare(id(1, 1), c.clone())
                .await
                .unwrap();
            let five = Lines::Counted {
                additions: 5,
                deletions: 0,
            };
            let mut moved = c.files[2].clone();
            moved.b_blob = Some(o('7'));
            cache
                .record_compare_counts(
                    id(1, 1),
                    o('a'),
                    o('b'),
                    vec![
                        (0, c.files[0].clone(), five),
                        (1, c.files[1].clone(), five),
                        (2, moved, five),
                    ],
                )
                .await
                .unwrap();
            let got = cache
                .version_compare(id(1, 1), o('a'), o('b'))
                .await
                .unwrap()
                .unwrap();
            let lines: Vec<Lines> = got.files.iter().map(|f| f.lines).collect();
            assert_eq!(lines, [five, Lines::Binary, Lines::NotCounted]);
        }

        /// A compare read again (`r`) keeps the counts ngt made for the
        /// same path and objects; a file whose object changed is counted
        /// again, and a new base takes no counts (review of #277).
        #[tokio::test]
        async fn a_read_again_keeps_counts_of_the_same_objects() {
            let (_dir, cache) = seeded("xray-compare-keep").await;
            let five = Lines::Counted {
                additions: 5,
                deletions: 1,
            };
            let first = compare(
                How::Rewritten,
                1_000,
                vec![
                    file("a.rs", five, None),
                    file("b.png", Lines::Binary, None),
                    file("c.rs", five, None),
                ],
            );
            cache.record_version_compare(id(1, 1), first).await.unwrap();
            let mut again = compare(
                How::Rewritten,
                2_000,
                vec![
                    file("a.rs", Lines::NotCounted, None),
                    file("b.png", Lines::NotCounted, None),
                    file("c.rs", Lines::NotCounted, None),
                ],
            );
            again.files[2].b_blob = Some(o('7'));
            cache.record_version_compare(id(1, 1), again).await.unwrap();
            let got = || cache.version_compare(id(1, 1), o('a'), o('b'));
            let lines: Vec<Lines> = got()
                .await
                .unwrap()
                .unwrap()
                .files
                .iter()
                .map(|f| f.lines)
                .collect();
            assert_eq!(lines, [five, Lines::Binary, Lines::NotCounted]);
            let moved = compare(
                How::NewBase,
                3_000,
                vec![file("a.rs", Lines::NotCounted, Some(false))],
            );
            assert!(cache.record_version_compare(id(1, 1), moved).await.unwrap());
            let f = &got().await.unwrap().unwrap().files[0];
            assert_eq!(
                f.lines,
                Lines::NotCounted,
                "counts between the heads never become a new base's"
            );
            // NEX-247: the PR's own change comes with the read (GitHub's
            // counts) and is stored whole with it.
            let mut own_read = compare(
                How::NewBase,
                4_000,
                vec![
                    file("a.rs", own((2, 1), (3, 0)), Some(false)),
                    file("b.png", Lines::NotGiven, Some(false)),
                    file("c.rs", Lines::NotCounted, Some(true)),
                ],
            );
            own_read.complete = false;
            cache
                .record_version_compare(id(1, 1), own_read.clone())
                .await
                .unwrap();
            assert_eq!(got().await.unwrap(), Some(own_read));
        }

        /// The schema refuses compare rows the code must never write.
        #[tokio::test]
        async fn the_schema_refuses_bad_compare_rows() {
            let (_dir, cache) = seeded("xray-compare-schema").await;
            let pushed = compare(
                How::Pushed,
                1_000,
                vec![file(
                    "a.rs",
                    Lines::Counted {
                        additions: 1,
                        deletions: 1,
                    },
                    None,
                )],
            );
            cache
                .record_version_compare(id(1, 1), pushed)
                .await
                .unwrap();
            let moved = Compare {
                b: o('c'),
                ..compare(
                    How::NewBase,
                    1_000,
                    vec![file("b.rs", Lines::NotCounted, Some(true))],
                )
            };
            cache.record_version_compare(id(1, 1), moved).await.unwrap();
            let conn = Connection::open(cache.path()).unwrap();
            let new_base = format!("b_oid = '{}'", o('c'));
            for bad in [
                format!("UPDATE version_compares SET b_oid = a_oid WHERE {new_base}"),
                "UPDATE version_compares SET how = 'new_base' WHERE how = 'pushed'".to_owned(),
                format!("UPDATE version_compares SET how = 'pushed' WHERE {new_base}"),
                "UPDATE version_compares SET how = 'base_not_known' WHERE how = 'pushed'"
                    .to_owned(),
                "UPDATE version_compares SET a_base = 'main'".to_owned(),
                "UPDATE version_compare_files SET deletions = NULL WHERE path = 'a.rs'".to_owned(),
                "UPDATE version_compare_files SET no_count = 'binary' WHERE path = 'a.rs'"
                    .to_owned(),
                "UPDATE version_compare_files SET no_count = 'huge'".to_owned(),
                "UPDATE version_compare_files SET no_count = 'too_slow'".to_owned(),
                "UPDATE version_compare_files SET is_dir = 1 WHERE path = 'a.rs'".to_owned(),
                // Counts only for one merge base; the base's files only
                // for two.
                format!(
                    "UPDATE version_compare_files SET additions = 1, deletions = 1 WHERE {new_base}"
                ),
                "UPDATE version_compare_files SET from_base = 1 WHERE path = 'a.rs'".to_owned(),
                "UPDATE version_compare_files SET a_blob = 'HEAD'".to_owned(),
                "UPDATE version_compare_files SET path = ''".to_owned(),
                // Whether both own lists are whole: only for a new base.
                "UPDATE version_compares SET own_complete = 1 WHERE how = 'pushed'".to_owned(),
                format!("UPDATE version_compares SET own_complete = 2 WHERE {new_base}"),
                // NEX-247: the PR's own change only on a file the PR
                // changed after a new base, all four counts or none, never
                // with counts between the heads; no word for the base's
                // own file.
                "UPDATE version_compare_files SET own_additions = 1, own_deletions = 1,
                   was_additions = 1, was_deletions = 1 WHERE path = 'a.rs'"
                    .to_owned(),
                "UPDATE version_compare_files SET additions = NULL, deletions = NULL,
                   own_additions = 1, own_deletions = 1, was_additions = 1, was_deletions = 1
                 WHERE path = 'a.rs'"
                    .to_owned(),
                format!(
                    "UPDATE version_compare_files SET own_additions = 1, own_deletions = 1,
                       was_additions = 1, was_deletions = 1 WHERE {new_base}"
                ),
                format!("UPDATE version_compare_files SET no_count = 'binary' WHERE {new_base}"),
                format!(
                    "UPDATE version_compare_files SET from_base = 0, own_additions = 1,
                       own_deletions = 1, was_additions = 1 WHERE {new_base}"
                ),
                format!(
                    "UPDATE version_compare_files SET from_base = 0, own_additions = 1,
                       own_deletions = 1, was_additions = 1, was_deletions = -1 WHERE {new_base}"
                ),
                format!(
                    "UPDATE version_compare_files SET from_base = 0, own_additions = 1,
                       own_deletions = 1, was_additions = 1, was_deletions = 1, additions = 1,
                       deletions = 1 WHERE {new_base}"
                ),
            ] {
                assert!(conn.execute_batch(&bad).is_err(), "{bad}");
            }
            // The rows the code writes after a new base.
            for good in [
                format!(
                    "UPDATE version_compare_files SET from_base = 0, own_additions = 1,
                       own_deletions = 0, was_additions = 2, was_deletions = 3 WHERE {new_base}"
                ),
                format!(
                    "UPDATE version_compare_files SET own_additions = NULL, own_deletions = NULL,
                       was_additions = NULL, was_deletions = NULL, no_count = 'not_utf8'
                     WHERE {new_base}"
                ),
            ] {
                conn.execute_batch(&good).unwrap();
            }
        }
    }
}

/// NEX-234: merged PRs come in slices read whole. A slice that meets the
/// window grows it; one that does not leaves the newer window; a read
/// older than a stored PR changes nothing; a slice of another branch is
/// dropped; a new default branch drops the old branch's PRs; the daily
/// prune keeps merged PRs as far back as a window may reach. The schema
/// refuses a list longer than the search reads.
#[tokio::test]
async fn merged_slices_grow_one_window_and_old_reads_change_nothing() {
    use crate::xray::path::{Facts, MergedPr, OwnersFile, PathKind, Slice};
    let dir = Dir::new("xray-path-window");
    let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let facts = |branch: &str| Facts {
        repo: write::RepoRecord {
            db_id: 7,
            node_id: "R_7".into(),
            full_name: "o/r".into(),
            is_private: false,
        },
        branch: Some(branch.into()),
        kind: PathKind::File,
        owners: OwnersFile::None,
        owner_errors: None,
    };
    let day = 86_400_000;
    let now = 200 * day;
    assert!(
        c.record_path_facts("a.rs".into(), facts("main"), now)
            .await
            .unwrap()
    );
    let pr = |title: &str| MergedPr {
        number: 1,
        title: title.into(),
        author: Some("lena".into()),
        author_kind: ngt_proto::AuthorKind::User,
        merged_at_ms: now - 5 * day,
        merge_oid: None,
        files: vec!["a.rs".into(), "b.rs".into()],
        files_total: 2,
        reviews: Vec::new(),
        reviews_total: 0,
    };
    let slice = |branch: &str, from: i64, to: i64, prs: Vec<MergedPr>, at: i64| Slice {
        branch: branch.into(),
        from_ms: from,
        to_ms: to,
        prs,
        fetched_at_ms: at,
    };
    let window = || async {
        c.merged_window(7, "main".into())
            .await
            .unwrap()
            .map(|w| (w.from_ms, w.to_ms))
    };
    assert!(
        c.record_merged_slice(7, slice("main", now - 10 * day, now, vec![pr("new")], now))
            .await
            .unwrap()
    );
    assert_eq!(window().await, Some((now - 10 * day, now)));
    // Older and apart: the newer window stays.
    c.record_merged_slice(
        7,
        slice("main", now - 30 * day, now - 20 * day, vec![], now),
    )
    .await
    .unwrap();
    assert_eq!(window().await, Some((now - 10 * day, now)));
    // Meets it: it grows.
    c.record_merged_slice(
        7,
        slice("main", now - 20 * day, now - 10 * day, vec![], now),
    )
    .await
    .unwrap();
    assert_eq!(window().await, Some((now - 20 * day, now)));
    // A read that started before the stored row changes nothing.
    c.record_merged_slice(7, slice("main", now - day, now, vec![pr("old")], now - 1))
        .await
        .unwrap();
    let title = || async {
        c.call(|conn| {
            conn.query_row("SELECT title FROM merged_prs WHERE number = 1", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .map_err(|e| Error::cache("t", e))
        })
        .await
        .unwrap()
    };
    assert_eq!(title().await.as_deref(), Some("new"));
    // Another branch than the facts': dropped.
    assert!(
        !c.record_merged_slice(7, slice("dev", now - day, now, vec![pr("dev")], now + 1))
            .await
            .unwrap()
    );
    assert_eq!(title().await.as_deref(), Some("new"));
    // The schema refuses more files than the search reads.
    let refused = c
        .call(move |conn| {
            conn.execute(
                "INSERT INTO merged_prs (repo_db_id, number, branch, title, merged_at_ms, listed,
                   total, reviews_json, reviews_total, fetched_at_ms)
                 VALUES (7, 2, 'main', 't', 1, 101, 101, '[]', 0, 1)",
                [],
            )
            .map_err(|e| Error::cache("t", e))
        })
        .await;
    assert!(refused.is_err());
    // The daily prune keeps what a window may reach (90 days).
    c.prune(now, vec!["s".into()]).await.unwrap();
    assert_eq!(title().await.as_deref(), Some("new"));
    assert_eq!(window().await, Some((now - 20 * day, now)));
    // Facts read with another path: `a.rs` keeps its own kind's time.
    assert!(
        c.record_path_facts("b.rs".into(), facts("main"), now + 1)
            .await
            .unwrap()
    );
    let ask = crate::xray::path::Ask::new("o/r", "a.rs", None).unwrap();
    let view = c.xray_path(ask, now + 1).await.unwrap();
    assert_eq!(view.kind, Some((PathKind::File, now)));
    assert_eq!(view.owners_at_ms, Some(now + 1));
    // A new default branch: the old branch's PRs and window go.
    assert!(
        c.record_path_facts("a.rs".into(), facts("trunk"), now + 2)
            .await
            .unwrap()
    );
    assert_eq!(title().await, None);
    assert_eq!(window().await, None);
}

/// NEX-234: the prune keeps merged PRs only as far back as a window may
/// reach (90 days), and a repo's facts for 30 days: older facts take the
/// window and its merged PRs with them. Pruned titles, paths and the
/// CODEOWNERS text leave the file and the WAL, by the manual and the
/// daily prune.
#[tokio::test]
async fn pruned_path_data_leaves_the_file() {
    use crate::xray::path::{Facts, MergedPr, OwnersFile, PathKind, Slice};
    for daily in [false, true] {
        let dir = Dir::new(if daily {
            "xray-path-prune-daily"
        } else {
            "xray-path-prune"
        });
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let day = 86_400_000;
        let t0 = 400 * day;
        let facts = Facts {
            repo: write::RepoRecord {
                db_id: 7,
                node_id: "R_7".into(),
                full_name: "o/r".into(),
                is_private: true,
            },
            branch: Some("main".into()),
            kind: PathKind::File,
            owners: OwnersFile::Text {
                place: ".github/CODEOWNERS".into(),
                text: "* @qpzmownerword\n".into(),
            },
            owner_errors: Some(vec![]),
        };
        c.record_path_facts("a.rs".into(), facts, t0).await.unwrap();
        let pr = |number: u64, ago: i64, title: &str, path: &str| MergedPr {
            number,
            title: title.into(),
            author: Some("lena".into()),
            author_kind: ngt_proto::AuthorKind::User,
            merged_at_ms: t0 - ago * day,
            merge_oid: None,
            files: vec!["a.rs".into(), path.into()],
            files_total: 2,
            reviews: Vec::new(),
            reviews_total: 0,
        };
        c.record_merged_slice(
            7,
            Slice {
                branch: "main".into(),
                from_ms: t0 - 120 * day,
                to_ms: t0,
                prs: vec![
                    pr(1, 100, "zqxoldtitleword", "zqxoldpathword.rs"),
                    pr(2, 10, "wvbnewtitleword", "wvbnewpathword.rs"),
                ],
                fetched_at_ms: t0,
            },
        )
        .await
        .unwrap();
        let prune = |at: i64| {
            let c = &c;
            async move {
                if daily {
                    c.prune_if_due(at, vec!["s".into()]).await.unwrap();
                } else {
                    c.prune(at, vec!["s".into()]).await.unwrap();
                }
            }
        };
        let numbers = || async {
            c.call(|conn| {
                conn.prepare("SELECT number FROM merged_prs ORDER BY number")
                    .and_then(|mut s| {
                        s.query_map([], |r| r.get::<_, i64>(0))?
                            .collect::<rusqlite::Result<Vec<i64>>>()
                    })
                    .map_err(|e| Error::cache("t", e))
            })
            .await
            .unwrap()
        };
        let before = file_bytes(&c);
        for word in ["zqxoldtitleword", "zqxoldpathword", "qpzmownerword"] {
            assert!(holds(&before, word), "the test sees `{word}`");
        }
        // Over 90 days: PR 1 goes; the window starts 90 days back.
        prune(t0 + day).await;
        assert_eq!(numbers().await, [2]);
        let w = c.merged_window(7, "main".into()).await.unwrap().unwrap();
        assert_eq!(w.from_ms, t0 + day - 90 * day);
        let after = file_bytes(&c);
        for word in ["zqxoldtitleword", "zqxoldpathword"] {
            assert!(!holds(&after, word), "`{word}` is still in the file");
        }
        assert!(holds(&after, "wvbnewtitleword"));
        // Facts over 30 days: the window and the merged PRs go too.
        prune(t0 + 31 * day).await;
        assert_eq!(numbers().await, Vec::<i64>::new());
        assert_eq!(c.merged_window(7, "main".into()).await.unwrap(), None);
        let after = file_bytes(&c);
        for word in ["wvbnewtitleword", "wvbnewpathword", "qpzmownerword"] {
            assert!(!holds(&after, word), "`{word}` is still in the file");
        }
    }
}

/// NEX-380: "new since you looked" in Landed is by when ngt mapped a
/// commit, as activity's is by when it stored an event.
mod landed_new {
    use super::search_more::landed;
    use super::*;
    use crate::cache::Window;
    use crate::events::Since;
    use crate::landed::PrLink;
    use std::time::Duration;

    const HOUR: i64 = 3_600_000;
    const NOW: i64 = 400 * HOUR;

    fn oid(id: u64) -> String {
        format!("{id:040}")
    }

    async fn read(cache: &Cache, since: Since, w: Window) -> crate::landed::Feed {
        let filter = crate::landed::Filter {
            since,
            ..Default::default()
        };
        cache
            .landed_feed_in(filter, w, vec![1], true)
            .await
            .unwrap()
    }

    fn rows(f: &crate::landed::Feed) -> Vec<(String, bool)> {
        f.rows.iter().map(|r| (r.oid.clone(), r.new)).collect()
    }

    /// A landing mapped after my mark is new; one mapped again keeps its
    /// number and stays seen. A merge from days ago that ngt mapped only
    /// now is new too: `--since last` reads it, whatever its time. The
    /// mark stops before a new landing the view hid.
    #[tokio::test]
    async fn a_landing_is_new_when_mapped_after_my_mark() {
        let dir = Dir::new("landed-new-mapped");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        landed(
            &cache,
            &[
                (1, NOW - 3 * HOUR, "first", PrLink::None),
                (2, NOW - 2 * HOUR, "second", PrLink::None),
            ],
            NOW - HOUR,
        )
        .await;
        let day = Window {
            since_ms: Some(NOW - 24 * HOUR),
            now_ms: NOW,
            ..Window::default()
        };
        let looked = read(&cache, Since::Ago(Duration::from_secs(86_400)), day.clone()).await;
        assert_eq!(looked.cursor, 2, "two commits mapped");
        assert_eq!(looked.new_count, 0, "no mark: nothing is new");
        let mark = looked.looked(|_| true);
        assert_eq!(mark, [(1, 2)]);

        // The next sync maps a new landing, one that merged 5 days ago,
        // and the first commit again.
        landed(
            &cache,
            &[
                (1, NOW - 3 * HOUR, "first", PrLink::None),
                (3, NOW - HOUR, "third", PrLink::None),
                (4, NOW - 120 * HOUR, "late", PrLink::None),
            ],
            NOW,
        )
        .await;
        let marks: std::collections::BTreeMap<u64, i64> = mark.into_iter().collect();
        let f = read(
            &cache,
            Since::Ago(Duration::from_secs(86_400)),
            Window {
                marks: marks.clone(),
                ..day
            },
        )
        .await;
        assert_eq!(
            rows(&f),
            [(oid(3), true), (oid(2), false), (oid(1), false)],
            "mapped again: not new again"
        );
        assert_eq!((f.new_count, f.cursor), (1, 4));

        let last = read(
            &cache,
            Since::LastLooked,
            Window {
                since_ms: None,
                after: Some(2),
                marks,
                now_ms: NOW,
            },
        )
        .await;
        assert_eq!(
            rows(&last),
            [(oid(3), true), (oid(4), true)],
            "since the mark, by mapping: the late merge too"
        );
        assert_eq!((last.total, last.new_count), (2, 2));
        assert_eq!(
            last.looked(|r| r.oid != oid(3)),
            [(1, 2)],
            "never past a new landing the view hid"
        );
        assert_eq!(last.looked(|_| true), [(1, 4)]);
    }

    /// One landing of `repo` (`org/repo<repo>`), event `id`, mapped now.
    async fn land_in(cache: &Cache, repo: u64, id: u64) {
        use crate::events::RepoEvents;
        use crate::landed::{EventState, LandedCommit, RepoLanded};
        cache
            .record_repo(
                RepoRecord {
                    db_id: repo,
                    node_id: format!("R_{repo}"),
                    full_name: format!("org/repo{repo}"),
                    is_private: false,
                },
                NOW,
            )
            .await
            .unwrap();
        let mut e = super::search_more::ev(id, NOW - HOUR);
        e.repo_db_id = repo;
        cache
            .record_repo_events(
                RepoEvents {
                    repo_db_id: repo,
                    events: vec![e],
                    etag: None,
                    complete_since_ms: None,
                    not_modified: false,
                    older_cursor: None,
                },
                NOW,
                NOW,
            )
            .await
            .unwrap();
        let key = format!("activity:{id}");
        let landed = RepoLanded {
            repo_db_id: repo,
            branch: None,
            commits: vec![LandedCommit {
                oid: oid(id),
                event_key: key.clone(),
                position: 0,
                headline: format!("landing {id}"),
                author_login: None,
                pr: PrLink::None,
                pr_facts: None,
                reverts: None,
            }],
            events: vec![(key, EventState::Done)],
            runs: vec![],
            push: None,
            queue: None,
            runs_full: false,
            chain: None,
            releases: None,
            frontier: crate::landed::Frontier::Keep,
            chain_below: None,
            sizes: Vec::new(),
            closes: Default::default(),
            run_facts: Default::default(),
            rollups: Default::default(),
        };
        cache.record_landed(landed, NOW, NOW).await.unwrap();
    }

    /// A resync of one repo (NEX-92) gives its new landings numbers after
    /// every stored one, also when another repo keeps its landings: the
    /// fresh cache counts from 1 again.
    #[tokio::test]
    async fn a_resync_numbers_its_landings_after_the_stored_ones() {
        let dir = Dir::new("landed-new-resync");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        land_in(&cache, 1, 1).await;
        land_in(&cache, 2, 2).await;
        let fresh_dir = Dir::new("landed-new-resync-fresh");
        let fresh = Cache::open(&fresh_dir.0, &owner(1, "repo")).unwrap();
        land_in(&fresh, 1, 3).await;
        land_in(&fresh, 1, 4).await;
        let fresh_path = fresh.path().to_owned();
        drop(fresh);
        cache.swap_repo_history(fresh_path, 1).await.unwrap();
        let w = Window {
            since_ms: Some(0),
            now_ms: NOW,
            ..Window::default()
        };
        let filter = crate::landed::Filter::default();
        let f = cache
            .landed_feed_in(filter, w, vec![1, 2], false)
            .await
            .unwrap();
        let mut seqs: Vec<(String, i64)> = f
            .rows
            .iter()
            .map(|r| (r.oid.clone(), r.mapped_seq))
            .collect();
        seqs.sort();
        assert_eq!(seqs, [(oid(2), 2), (oid(3), 3), (oid(4), 4)]);
        assert_eq!(f.cursor, 4);
        land_in(&cache, 2, 5).await;
        let f = cache
            .landed_feed_in(
                crate::landed::Filter::default(),
                Window {
                    since_ms: Some(0),
                    now_ms: NOW,
                    ..Window::default()
                },
                vec![1, 2],
                false,
            )
            .await
            .unwrap();
        assert_eq!(f.cursor, 5, "the counter goes on after them");
    }

    /// Rows stored before step 69 take their rowid as their number, so
    /// every later mark is above them: they are never new. A commit
    /// mapped after the upgrade gets the next number. The schema refuses
    /// a row with no number and a number that changes.
    #[tokio::test]
    async fn landings_stored_before_the_step_are_numbered_below_every_mark() {
        let dir = Dir::new("landed-new-upgrade");
        let path = Cache::open(&dir.0, &owner(1, "repo"))
            .unwrap()
            .path()
            .to_owned();
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(UNDO_70).unwrap();
        conn.execute_batch(&format!(
            "DROP TRIGGER landed_mapped_seq_stays; DROP TRIGGER landed_mapped_seq_required;
             DROP INDEX landed_mapped_seq; ALTER TABLE landed_commits DROP COLUMN mapped_seq;
             DELETE FROM meta WHERE key = 'landed_seq';
             INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
               VALUES (1, 'R_1', 'org/repo1', 0, 1);
             INSERT INTO events (event_key, repo_db_id, kind, git_ref, after_oid, occurred_at,
                                 occurred_at_ms, fetched_at_ms, seq)
               VALUES ('activity:1', 1, 'push', 'refs/heads/main', '{a}', 't', 1, 1, 1),
                      ('activity:2', 1, 'push', 'refs/heads/main', '{b}', 't', 2, 2, 2);
             UPDATE meta SET value = '2' WHERE key = 'event_seq';
             INSERT INTO landed_commits (repo_db_id, oid, event_key, position, headline, pr_state)
               VALUES (1, '{a}', 'activity:1', 0, 'a', 'none'),
                      (1, '{b}', 'activity:2', 0, 'b', 'none');
             PRAGMA user_version = 68;",
            a = oid(1),
            b = oid(2),
        ))
        .unwrap();
        drop(conn);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        landed(&cache, &[(3, NOW - HOUR, "after", PrLink::None)], NOW).await;
        let f = read(
            &cache,
            Since::Ago(crate::landed::REACH),
            Window {
                since_ms: Some(0),
                now_ms: NOW,
                ..Window::default()
            },
        )
        .await;
        let mut seqs: Vec<(String, i64)> = f
            .rows
            .iter()
            .map(|r| (r.oid.clone(), r.mapped_seq))
            .collect();
        seqs.sort();
        assert_eq!(seqs, [(oid(1), 1), (oid(2), 2), (oid(3), 3)]);
        assert_eq!(f.cursor, 3);
        drop(cache);
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        let no_number = conn.execute(
            "INSERT INTO landed_commits (repo_db_id, oid, event_key, position, headline, pr_state)
               VALUES (1, ?1, 'activity:3', 1, 'x', 'none')",
            [oid(9)],
        );
        assert!(no_number.is_err(), "a row needs its number");
        let moved = conn.execute(
            "UPDATE landed_commits SET mapped_seq = 99 WHERE mapped_seq = 1",
            [],
        );
        assert!(moved.is_err(), "a number never changes");
    }
}

/// An account hold must cover keys that did not exist when it was stored.
#[tokio::test]
async fn new_sections_inherit_account_holds_without_claiming_a_sync() {
    let dir = Dir::new("new-section-hold");
    let writer = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let reader = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let other = Cache::open(&dir.0, &owner(2, "repo")).unwrap();
    let network = Error::Network {
        host: "github.com".into(),
        message: "offline".into(),
    };
    writer
        .record_section_failure("old".into(), 100, &network, Some(900))
        .await
        .unwrap();
    assert_eq!(
        reader
            .schedule_state("new".into())
            .await
            .unwrap()
            .next_allowed_at_ms,
        None,
        "another section's network backoff stays local"
    );
    writer.hold_sections("limited".into(), 600).await.unwrap();
    let state = reader.schedule_state("new".into()).await.unwrap();
    assert_eq!(
        state.next_allowed_at_ms,
        Some(600),
        "a section's rate limit binds new keys"
    );
    assert_eq!(
        (state.last_attempt_at_ms, state.next_due_at_ms),
        (None, None)
    );
    assert!(
        reader
            .section("new".into(), 1)
            .await
            .unwrap()
            .sync
            .is_none()
    );
    writer.hold_events(800).await.unwrap();
    assert_eq!(
        reader
            .schedule_state("new".into())
            .await
            .unwrap()
            .next_allowed_at_ms,
        Some(800)
    );
    assert_eq!(
        reader
            .schedule_state("old".into())
            .await
            .unwrap()
            .next_allowed_at_ms,
        Some(900),
        "the section's own longer backoff stays"
    );
    assert_eq!(
        other
            .schedule_state("new".into())
            .await
            .unwrap()
            .next_allowed_at_ms,
        None,
        "the hold belongs to one account"
    );
}

/// Facts a normal search can carry. The body and optional fields make
/// repeated final storage exercise the same tables as a real page.
fn page_write_pr(n: u64) -> PrRecord {
    let mut p = with_ci(
        pr(1, n, "Update the parser", 10),
        Some(CiState::Failure),
        None,
    );
    p.body = "A stored description.\n".repeat(100);
    let d = p.details.as_mut().unwrap();
    d.base_ref = Some("main".into());
    d.head_ref = Some(format!("feature-{n}"));
    d.stack = Some(None);
    d.read_by_viewer = Some(Some(false));
    d.size = Some(Some(SIZE));
    d.mergeable = Some(Some(Mergeable::Mergeable));
    p
}

#[tokio::test]
async fn finishing_stored_pages_keeps_rows_and_completes_the_sync_without_rewrites() {
    let dir = Dir::new("page-final-writes");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 50, true, vec![page_write_pr(3)]))
        .await
        .unwrap();
    let rows = vec![page_write_pr(1), page_write_pr(2)];
    cache
        .record_section_page("s".into(), 100, rows.clone())
        .await
        .unwrap();
    let conn = Connection::open(cache.path()).unwrap();
    conn.execute_batch("CREATE TABLE repeated_updates (name TEXT NOT NULL);")
        .unwrap();
    for table in [
        "repos",
        "repo_names",
        "pull_requests",
        "pr_bodies",
        "section_members",
    ] {
        conn.execute_batch(&format!("CREATE TRIGGER count_{table}_update AFTER UPDATE ON {table} BEGIN INSERT INTO repeated_updates VALUES ('{table}'); END;")).unwrap();
    }
    // A final answer can omit CI that the page already knew. Its retained
    // state is unchanged too; compare effective values, not raw inputs.
    let mut final_rows = rows.clone();
    for p in &mut final_rows {
        let d = p.details.as_mut().unwrap();
        d.ci_state = None;
        d.ci_known = false;
    }
    let result = cache
        .record_section_fetch(fetch("s", 100, true, final_rows))
        .await
        .unwrap();
    let writes: i64 = conn
        .query_row("SELECT count(*) FROM repeated_updates", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        writes, 0,
        "completing pages must not repeat unchanged row updates"
    );
    assert_eq!(result.members_removed, 1);
    let view = cache.section("s".into(), 10).await.unwrap();
    assert_eq!(view.prs.len(), 2);
    let sync = view.sync.unwrap();
    assert_eq!(sync.last_synced_at_ms, Some(100));
    assert_eq!(sync.complete, Some(true));
    for n in [1, 2] {
        let stored = cache.get_pr(id(1, n)).await.unwrap().unwrap();
        assert_eq!(stored.body, rows[0].body);
        assert_eq!(
            stored.summary.details.unwrap().ci_state,
            Some(CiState::Failure)
        );
    }
    // A later full read must still move the ages, even with equal facts.
    cache
        .record_section_fetch(fetch("s", 200, true, rows))
        .await
        .unwrap();
    let times: (i64, i64, i64) = conn.query_row("SELECT p.fetched_at_ms, p.ci_at_ms, m.last_seen_ms FROM pull_requests p JOIN section_members m ON m.pr_pk=p.pk WHERE p.number=1", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(times, (200, 200, 200));
}

#[tokio::test]
async fn equal_fetch_times_still_store_changed_page_facts() {
    let dir = Dir::new("page-equal-time-facts");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let original = page_write_pr(1);
    cache
        .record_section_page("s".into(), 100, vec![original.clone()])
        .await
        .unwrap();
    let mut changed = original;
    changed.title = "Fix the parser".into();
    changed.body = "New description".into();
    let d = changed.details.as_mut().unwrap();
    d.ci_state = Some(CiState::Success);
    d.size.as_mut().unwrap().as_mut().unwrap().additions += 1;
    d.read_by_viewer = Some(Some(true));
    d.mergeable = Some(Some(Mergeable::Conflicting));
    cache
        .record_section_fetch(fetch("s", 100, true, vec![changed]))
        .await
        .unwrap();
    let stored = cache.get_pr(id(1, 1)).await.unwrap().unwrap();
    assert_eq!(stored.summary.title, "Fix the parser");
    assert_eq!(stored.body, "New description");
    let details = stored.summary.details.unwrap();
    assert_eq!(details.ci_state, Some(CiState::Success));
    assert_eq!(details.size.unwrap().additions, SIZE.additions + 1);
    assert_eq!(details.read_by_viewer, Some(true));
    assert_eq!(details.mergeable.unwrap().0, Mergeable::Conflicting);
}

/// Run alone in an optimized build. This measures work; it sets no
/// wall-time gate on a shared runner and makes no host requests.
#[tokio::test]
#[ignore = "local preview cost measurement; run with --profile bench"]
#[allow(clippy::assertions_on_constants)]
async fn repeated_preview_read_cost() {
    assert!(!cfg!(debug_assertions), "use --profile bench");
    const SAMPLES: usize = 200;
    let rich = "## Stored facts\n\n- [ ] Check **the result** and [the source](https://example.com).\n\n<details>\n<summary>More facts</summary>\n\nA stored description with `code`.\n\n</details>\n\n";
    for (case, bytes, checks, threads) in [
        ("compact", 2_048usize, 20usize, 10usize),
        ("long", 65_536, 100, 100),
        ("many_checks", 65_536, 2_000, 100),
    ] {
        let dir = Dir::new(&format!("preview-read-cost-{case}"));
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let body = rich.repeat(bytes / rich.len());
        let checks = (0..checks)
            .map(|n| check(&format!("run:{n}"), "FAILURE"))
            .collect();
        let threads = (0..threads)
            .map(|n| thread(&format!("T{n}"), false, &[n as u64 + 1]))
            .collect();
        let mut d = detail(checks, threads);
        d.pr = on_base(1, 1, HEAD_A, "main", 10);
        d.pr.body = body.clone();
        cache.record_pr_detail(200, d).await.unwrap();
        let expected = cache.get_pr_preview(id(1, 1)).await.unwrap().unwrap();
        let body_bytes = body.len();
        let check_count = expected.detail.as_ref().unwrap().checks.len();
        let thread_count = expected.detail.as_ref().unwrap().threads.len();
        // Time inside the real reader. Core tests add a blocking wait
        // around reader replies to hold the paused clock; exclude that
        // test-only handoff, as well as session and terminal latency.
        let (parse_ns, id_ns, number_ns) = cache
            .read(move |conn| {
                let key = id(1, 1);
                let host = Host::github_com();
                let mut parse_ns = Vec::with_capacity(SAMPLES);
                let mut id_ns = Vec::with_capacity(SAMPLES);
                let mut number_ns = Vec::with_capacity(SAMPLES);
                for _ in 0..20 {
                    std::hint::black_box(crate::markdown::Doc::parse(&body));
                    std::hint::black_box(read::get_pr_preview(conn, &host, &key)?.unwrap());
                }
                for _ in 0..SAMPLES {
                    let began = std::time::Instant::now();
                    let parsed = std::hint::black_box(crate::markdown::Doc::parse(
                        std::hint::black_box(&body),
                    ));
                    parse_ns.push(began.elapsed().as_nanos() as u64);
                    assert_eq!(parsed, *expected.doc);
                    let began = std::time::Instant::now();
                    let by_id = read::get_pr_preview(conn, &host, &key)?.unwrap();
                    id_ns.push(began.elapsed().as_nanos() as u64);
                    assert_eq!(by_id, expected, "a measured read must keep every fact");
                    let began = std::time::Instant::now();
                    let found = read::find_pr(conn, &host, "org/repo1", 1)?.unwrap();
                    let by_number = read::get_pr_preview(conn, &host, &found)?.unwrap();
                    number_ns.push(began.elapsed().as_nanos() as u64);
                    assert_eq!(by_number, expected);
                }
                Ok((parse_ns, id_ns, number_ns))
            })
            .await
            .unwrap();
        println!(
            "PREVIEW_COST {}",
            serde_json::json!({
                "case": case, "body_bytes": body_bytes,
                "checks": check_count,
                "threads": thread_count,
                "parse_ns": parse_ns, "id_ns": id_ns, "number_ns": number_ns,
            })
        );
    }
}

/// NEX-387: base drift as stored. With the stored chain of the default
/// branch holding the merge base and the tip: first-parent commits, the
/// PRs that landed them and the commits without one. A merge base off
/// the chain: GitHub's count, merges included. An older read never
/// replaces a newer one; a failure shows only when it is newer than the
/// facts; facts for another head are not shown. The schema refuses
/// half a read.
#[tokio::test]
async fn base_drift_counts_the_chain_and_keeps_the_newer_read() {
    use crate::drift::{Drift, Facts, MergeBase};
    let dir = Dir::new("base-drift");
    let o = |c: char| c.to_string().repeat(40);
    let head = o('e');
    let mine = |head: &str| {
        let mut p = with_ci(pr(7, 1, "mine", 1_000), None, None);
        let d = p.details.as_mut().unwrap();
        d.head_sha = Some(head.to_owned());
        d.base_ref = Some("main".into());
        p
    };
    let id = PrId {
        host: Host::github_com(),
        repo_db_id: 7,
        number: 1,
    };
    let facts = |mb: char, at: i64| Facts {
        head_oid: o('e'),
        base_ref: "main".into(),
        read: MergeBase {
            default_branch: "main".into(),
            tip_oid: o('d'),
            tip_at_ms: Some(at - 1),
            merge_base_oid: o(mb),
            merge_base_at_ms: Some(at - 10),
            host_commits: 9,
        },
        fetched_at_ms: at,
    };
    let path = {
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_page("s".into(), 1_000, vec![mine(&head)])
            .await
            .unwrap();
        let stored = cache.get_pr(id.clone()).await.unwrap().unwrap().drift;
        assert_eq!(stored, Some(Drift::NotRead { failed: None }));
        cache.path().to_owned()
    };
    wait_until_closed(&path);
    // The chain a → d; b landed by PR 10, c by no PR, d by PR 11.
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO landed_sync (repo_db_id, branch, last_attempt_ms) VALUES (7, 'main', 1);
         INSERT INTO main_chain (repo_db_id, oid, seq)
           VALUES (7, '{a}', 1), (7, '{b}', 2), (7, '{c}', 3), (7, '{d}', 4);
         INSERT INTO events (event_key, repo_db_id, kind, git_ref, after_oid, occurred_at,
                             occurred_at_ms, fetched_at_ms, seq)
           VALUES ('activity:1', 7, 'push', 'refs/heads/main', '{d}', 't', 1, 1, 1);
         INSERT INTO landed_events (event_key, state) VALUES ('activity:1', 'done');
         INSERT INTO landed_commits (repo_db_id, oid, event_key, position, headline, pr_state,
                                     pr_number, mapped_seq)
           VALUES (7, '{b}', 'activity:1', 2, 'b', 'pr', 10, 1),
                  (7, '{c}', 'activity:1', 1, 'c', 'none', NULL, 2),
                  (7, '{d}', 'activity:1', 0, 'd', 'pr', 11, 3);",
        a = o('a'),
        b = o('b'),
        c = o('c'),
        d = o('d'),
    ))
    .unwrap();
    // Half a read, an error without its time, and neither.
    for bad in [
        "INSERT INTO pr_base_drift (pr_pk, head_oid, fetched_at_ms) VALUES (1, 'x', 1)".to_owned(),
        format!(
            "INSERT INTO pr_base_drift (pr_pk, head_oid, base_ref, default_branch, tip_oid,
               merge_base_oid, host_commits) VALUES (1, '{a}', 'main', 'main', '{a}', '{a}', 1)",
            a = o('a')
        ),
        "INSERT INTO pr_base_drift (pr_pk, error) VALUES (1, 'host')".to_owned(),
        format!(
            "INSERT INTO pr_base_drift (pr_pk, head_oid, base_ref, default_branch, tip_oid,
               merge_base_oid, host_commits, error, error_at_ms)
             VALUES (1, '{a}', 'main', 'main', '{a}', '{a}', 1, 'host', 1)",
            a = o('a')
        ),
        "INSERT INTO pr_base_drift (pr_pk) VALUES (1)".to_owned(),
        format!(
            "INSERT INTO pr_base_drift (pr_pk, head_oid, base_ref, default_branch, tip_oid,
               merge_base_oid, host_commits, fetched_at_ms)
             VALUES (1, '{a}', 'main', 'main', '{a}', '{a}', -1, 1)",
            a = o('a')
        ),
    ] {
        assert!(conn.execute(&bad, []).is_err(), "accepted: {bad}");
    }
    drop(conn);
    wait_until_closed(&path);
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let moved = || async {
        match cache
            .get_pr(id.clone())
            .await
            .unwrap()
            .unwrap()
            .drift
            .unwrap()
        {
            Drift::Read(m) => *m,
            other => panic!("{other:?}"),
        }
    };
    assert!(
        cache
            .record_drift(id.clone(), facts('a', 5_000))
            .await
            .unwrap()
    );
    let m = moved().await;
    assert_eq!(
        (m.commits, m.first_parent, m.without_pr),
        (3, true, Some(1))
    );
    assert_eq!((m.prs.total, m.prs.complete), (Some(2), false));
    assert_eq!(m.prs.not_checked(), Some(2));
    // An older read changes nothing; an older failure is not shown, a
    // newer one is, with the facts read before.
    assert!(
        !cache
            .record_drift(id.clone(), facts('b', 4_000))
            .await
            .unwrap()
    );
    assert_eq!(moved().await.merge_base_oid, o('a'));
    cache
        .record_drift_failed(id.clone(), "host", 4_500, &o('e'), "main")
        .await
        .unwrap();
    assert_eq!(moved().await.failed, None);
    cache
        .record_drift_failed(id.clone(), "rate_limited", 6_000, &o('e'), "main")
        .await
        .unwrap();
    let failed = moved().await.failed.unwrap();
    assert_eq!(
        (failed.code.as_str(), failed.at_ms),
        ("rate_limited", 6_000)
    );
    assert_eq!(moved().await.commits, 3);
    // A newer read clears the failure. Its merge base is off the chain.
    assert!(
        cache
            .record_drift(id.clone(), facts('z', 7_000))
            .await
            .unwrap()
    );
    let m = moved().await;
    assert_eq!(
        (m.commits, m.first_parent, m.without_pr, m.failed),
        (9, false, None, None)
    );
    assert_eq!(
        (m.prs.total, m.prs.not_known),
        (None, Some(crate::drift::NotKnown::NotChecked))
    );
    // A failed read of the merged PRs after a good compare is the PRs'
    // own (NEX-410): the commit facts stay fresh and show no failure.
    cache
        .record_drift_prs_failed(id.clone(), "rate_limited", 7_000)
        .await
        .unwrap();
    let m = moved().await;
    assert_eq!(m.failed, None);
    assert_eq!(
        m.prs_failed.map(|f| (f.code, f.at_ms)),
        Some(("rate_limited".to_owned(), 7_000))
    );
    // A failed compare of the old head, then a new head: the failure is
    // the old head's (NEX-410), so the new head is not read yet, with no
    // failure that would hold its read.
    cache
        .record_drift_failed(id.clone(), "host", 7_500, &o('e'), "main")
        .await
        .unwrap();
    cache
        .record_section_page("s".into(), 8_000, vec![mine(&o('f'))])
        .await
        .unwrap();
    let stored = cache.get_pr(id.clone()).await.unwrap().unwrap().drift;
    assert_eq!(stored, Some(Drift::NotRead { failed: None }));
    // A failure of the new head's own read shows.
    cache
        .record_drift_failed(id.clone(), "not_found", 8_500, &o('f'), "main")
        .await
        .unwrap();
    let stored = cache.get_pr(id.clone()).await.unwrap().unwrap().drift;
    let Some(Drift::NotRead { failed: Some(f) }) = stored else {
        panic!("{stored:?}")
    };
    assert_eq!(f.code, "not_found");
}

/// NEX-387: base drift fills the merged-PR store of `:xray path` without
/// a path read. With no path facts, the caller read the default branch:
/// a slice is stored, and rows of another branch go. With path facts, a
/// slice of another branch is dropped, as before. The daily prune keeps
/// the window of a repo whose PR's drift was read.
#[tokio::test]
async fn base_drift_fills_the_merged_store_and_the_prune_keeps_it() {
    use crate::xray::path::{MergedPr, Slice};
    let dir = Dir::new("base-drift-merged");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let now = 100 * 86_400_000;
    let mut mine = with_ci(pr(7, 1, "mine", now), None, None);
    mine.details.as_mut().unwrap().base_ref = Some("main".into());
    cache
        .record_section_page("s".into(), now, vec![mine])
        .await
        .unwrap();
    let id = PrId {
        host: Host::github_com(),
        repo_db_id: 7,
        number: 1,
    };
    let slice = |branch: &str, number: u64| Slice {
        branch: branch.into(),
        from_ms: now - 86_400_000,
        to_ms: now,
        prs: vec![MergedPr {
            number,
            title: "merged".into(),
            author: Some("a".into()),
            author_kind: ngt_proto::AuthorKind::User,
            merged_at_ms: now - 1_000,
            merge_oid: None,
            files: vec!["src/a.rs".into()],
            files_total: 1,
            reviews: Vec::new(),
            reviews_total: 0,
        }],
        fetched_at_ms: now,
    };
    let count = |table: &'static str| {
        let cache = cache.clone();
        async move {
            cache
                .read(move |conn| {
                    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
                        r.get::<_, i64>(0)
                    })
                    .map_err(|e| Error::cache("count", e))
                })
                .await
                .unwrap()
        }
    };
    assert!(
        cache
            .record_merged_slice(7, slice("main", 10))
            .await
            .unwrap()
    );
    assert!(
        cache
            .record_merged_slice(7, slice("trunk", 11))
            .await
            .unwrap()
    );
    assert_eq!(
        (count("merged_prs").await, count("merged_windows").await),
        (1, 1)
    );
    assert_eq!(
        cache.merged_window(7, "main".into()).await.unwrap(),
        None,
        "the other branch's window went"
    );
    // The prune keeps the window only while a drift row names the repo.
    cache.prune(now, vec!["s".into()]).await.unwrap();
    assert_eq!(count("merged_windows").await, 0);
    cache
        .record_merged_slice(7, slice("trunk", 11))
        .await
        .unwrap();
    let facts = crate::drift::Facts {
        head_oid: "a".repeat(40),
        base_ref: "trunk".into(),
        read: crate::drift::MergeBase {
            default_branch: "trunk".into(),
            tip_oid: "d".repeat(40),
            tip_at_ms: None,
            merge_base_oid: "b".repeat(40),
            merge_base_at_ms: Some(now - 86_400_000),
            host_commits: 1,
        },
        fetched_at_ms: now,
    };
    assert!(cache.record_drift(id, facts).await.unwrap());
    cache.prune(now, vec!["s".into()]).await.unwrap();
    assert_eq!(
        (count("merged_prs").await, count("merged_windows").await),
        (1, 1)
    );
}

/// A migrated cache file, opened raw: for the schema's own rules.
fn issue_schema_conn(name: &str) -> (Dir, Connection) {
    let dir = Dir::new(name);
    let path = Cache::file_path(&dir.0, &owner(1, "repo").account);
    drop(Cache::open(&dir.0, &owner(1, "repo")).unwrap());
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
           VALUES (7, 'R_7', 'cli/cli', 0, 1);",
    )
    .unwrap();
    (dir, conn)
}

const ISSUE_COLUMNS: &str = "repo_db_id, number, node_id, title, state, state_reason,
    state_reason_known, type_known, author_login, author_kind, author_association, labels_json,
    labels_total, assignees_json, assignees_total, created_at_ms, updated_at_ms, host_updated_at, closed_at_ms,
    fetched_at_ms, closer_json, fixes_total, fixes_at_ms, moved_to";

/// One issue row in SQL, valid unless `change` makes it not.
fn issue_sql(number: u64, node: &str, change: &str) -> String {
    let mut values = [
        ("repo_db_id", "7".to_owned()),
        ("number", number.to_string()),
        ("node_id", format!("'{node}'")),
        ("title", "'t'".into()),
        ("state", "'closed'".into()),
        ("state_reason", "'COMPLETED'".into()),
        ("state_reason_known", "1".into()),
        ("type_known", "1".into()),
        ("author_login", "'octocat'".into()),
        ("author_kind", "'user'".into()),
        ("author_association", "'NONE'".into()),
        ("labels_json", "'[]'".into()),
        ("labels_total", "0".into()),
        ("assignees_json", "'[]'".into()),
        ("assignees_total", "0".into()),
        ("created_at_ms", "1".into()),
        ("updated_at_ms", "2".into()),
        ("host_updated_at", "'2026-11-16T00:00:00Z'".into()),
        ("closed_at_ms", "2".into()),
        ("fetched_at_ms", "3".into()),
        ("closer_json", "'{\"kind\":\"no_closer\"}'".into()),
        ("fixes_total", "1".into()),
        ("fixes_at_ms", "3".into()),
        ("moved_to", "NULL".into()),
    ];
    for part in change.split(';').filter(|p| !p.trim().is_empty()) {
        let (k, v) = part.split_once('=').unwrap();
        let slot = values.iter_mut().find(|(c, _)| *c == k.trim()).unwrap();
        slot.1 = v.trim().to_owned();
    }
    let list: Vec<&str> = values.iter().map(|(_, v)| v.as_str()).collect();
    format!(
        "INSERT INTO issues ({ISSUE_COLUMNS}) VALUES ({})",
        list.join(", ")
    )
}

/// NEX-421 (ADR 0034): the schema rejects issue rows the code must never
/// write: a state with facts of another state, a count below its list,
/// a part half read, a fix PR outside the read, a second live row for one
/// node ID, a triage decision of the wrong shape.
#[test]
fn the_issue_tables_reject_rows_the_code_never_writes() {
    let (_dir, conn) = issue_schema_conn("issue-schema-rules");
    conn.execute_batch(&issue_sql(1, "I_1", "")).unwrap();
    for (change, why) in [
        (
            "state = 'open'; closer_json = NULL",
            "an open issue with a close time",
        ),
        (
            "state = 'open'; closed_at_ms = NULL",
            "an open issue with a closer",
        ),
        ("state = 'merged'", "a state issues do not have"),
        ("closed_at_ms = NULL", "a closed issue with no close time"),
        ("moved_to = 'issue:gh:7:2'", "moved to itself"),
        ("state_reason = ''", "an empty reason"),
        ("state_reason = 'MAYBE'", "a reason GitHub does not have"),
        ("state_reason = 'REOPENED'", "a closed issue reopened"),
        (
            "state = 'open'; closed_at_ms = NULL; closer_json = NULL",
            "an open issue done",
        ),
        ("state_reason_known = 0", "a reason that is not known"),
        ("state_reason_known = 2", "a flag that is no flag"),
        (
            "assignees_json = '[{\"login\":\"a\"}]'",
            "more assignees than the count",
        ),
        ("labels_json = '{}'", "labels not a list"),
        (
            "labels_json = '[{\"name\":\"bug\",\"color\":\"d73a4a\"}]'",
            "more labels than the count",
        ),
        ("author_kind = 'robot'", "a kind ngt does not store"),
        ("author_login = NULL", "a kind with no account"),
        ("author_association = ''", "an empty association"),
        ("fixes_total = NULL", "a fixes read time with no count"),
        (
            "closer_json = '{\"kind\":\"pr\"}'",
            "a PR closer with no PR",
        ),
        (
            "closer_json = '{\"kind\":\"commit\"}'",
            "a commit closer with no oid",
        ),
        (
            "closer_json = '{\"kind\":\"magic\"}'",
            "a closer kind ngt does not know",
        ),
        (
            "moved_to = 'pr:gh:7:2'",
            "moved to something that is not an issue",
        ),
        ("node_id = ''", "no node ID"),
    ] {
        let sql = issue_sql(2, "I_2", change);
        assert!(conn.execute_batch(&sql).is_err(), "{why}: {sql}");
    }
    // Half a summary is no summary.
    assert!(
        conn.execute_batch(&format!(
            "{}; UPDATE issues SET sub_total = 3 WHERE number = 3",
            issue_sql(3, "I_3", "")
        ))
        .is_err()
    );
    conn.execute_batch("DELETE FROM issues WHERE number = 3")
        .unwrap();
    for bad in [
        "UPDATE issues SET sub_total = 2, sub_completed = 3 WHERE number = 1",
        "UPDATE issues SET blocked_by_total = 1, blocked_by_open = 1 WHERE number = 1",
        "UPDATE issues SET type_known = 0, type_name = 'Bug' WHERE number = 1",
        "UPDATE issues SET parent_json = '{\"number\":1}' WHERE number = 1",
        "UPDATE issues SET comments_total = -1 WHERE number = 1",
    ] {
        assert!(conn.execute_batch(bad).is_err(), "{bad}");
    }
    conn.execute_batch(
        "UPDATE issues SET sub_total = 2, sub_completed = 1, blocked_by_total = 1,
           blocked_by_open = 0, blocking_total = 0, blocking_open = 0,
           parent_json = '{\"repo_db_id\":7,\"full_name\":\"cli/cli\",\"number\":9}',
           duplicate_of_json = 'null', type_name = 'Bug', comments_total = 0
         WHERE number = 1",
    )
    .unwrap();

    // One live row per node ID; a moved row keeps its node ID.
    assert!(conn.execute_batch(&issue_sql(4, "I_1", "")).is_err());
    conn.execute_batch("UPDATE issues SET moved_to = 'issue:gh:8:1' WHERE number = 1;")
        .unwrap();
    conn.execute_batch(&issue_sql(4, "I_1", "")).unwrap();
    assert!(
        conn.execute_batch("UPDATE issues SET moved_to = NULL WHERE number = 1")
            .is_err(),
        "two live rows for one node ID"
    );

    // Fix PRs: only inside a read of the closing PRs, below its count.
    let fix = |issue: u64, position: u64, extra: &str| {
        format!(
            "INSERT INTO issue_fixes (issue_pk, position, pr_node_id, pr_repo_db_id,
               pr_full_name, pr_number, state, is_draft, created_at_ms, merged_at_ms,
               merge_oid, review_known, ci_known)
             SELECT pk, {position}, 'PR_{position}', 7, 'cli/cli', 10, {extra}, 0, 1
             FROM issues WHERE number = {issue}"
        )
    };
    let merged = format!("'merged', 0, 1, 2, '{}'", "a".repeat(40));
    conn.execute_batch(&fix(4, 0, &merged)).unwrap();
    for (sql, why) in [
        (fix(4, 1, &merged), "beyond the count of 1"),
        (
            fix(4, 0, "'open', 0, 1, NULL, NULL"),
            "a second fix at one place",
        ),
        (fix(4, 2, "'open', 0, 1, 2, NULL"), "beyond the count"),
        (
            "UPDATE issue_fixes SET position = 1".to_owned(),
            "moved beyond the count",
        ),
        (
            "UPDATE issue_fixes SET merged_at_ms = NULL".to_owned(),
            "merged with no merge time",
        ),
        (
            "UPDATE issue_fixes SET state = 'open'".to_owned(),
            "open with a merge time",
        ),
        (
            "UPDATE issue_fixes SET merge_oid = 'XYZ'".to_owned(),
            "a merge commit that is no oid",
        ),
        (
            "UPDATE issue_fixes SET review_decision = 'approved'".to_owned(),
            "a review decision with review_known 0",
        ),
        (
            "UPDATE issue_fixes SET ci_known = 0, ci_state = 'success'".to_owned(),
            "CI with ci_known 0",
        ),
    ] {
        assert!(conn.execute_batch(&sql).is_err(), "{why}");
    }
    conn.execute_batch("UPDATE issues SET fixes_total = NULL, fixes_at_ms = NULL WHERE number = 1")
        .unwrap();
    assert!(
        conn.execute_batch(&fix(1, 0, "'open', 0, 1, NULL, NULL"))
            .is_err(),
        "a fix with the closing PRs not read"
    );

    // Comments belong to a detail read.
    assert!(
        conn.execute_batch(
            "INSERT INTO issue_comments (issue_pk, node_id, author_association, body,
               created_at_ms, updated_at_ms, is_minimized)
             SELECT pk, 'IC_1', 'NONE', 'b', 1, 1, 0 FROM issues WHERE number = 4"
        )
        .is_err(),
        "a comment with no detail read"
    );
    conn.execute_batch(
        "INSERT INTO issue_details (issue_pk, fetched_at_ms, comments_total, older, timeline_json)
           SELECT pk, 3, 1, 0, '{\"total\":0,\"items\":[]}' FROM issues WHERE number = 4;
         INSERT INTO issue_comments (issue_pk, node_id, author_association, body,
             created_at_ms, updated_at_ms, is_minimized)
           SELECT pk, 'IC_1', 'NONE', 'findable words', 1, 1, 0 FROM issues WHERE number = 4;",
    )
    .unwrap();
    assert!(
        conn.execute_batch(
            "UPDATE issue_details SET timeline_json = '{\"total\":0,\"items\":[1]}'"
        )
        .is_err(),
        "more timeline items than the host's count"
    );
    assert!(
        conn.execute_batch("UPDATE issue_comments SET minimized_reason = 'spam'")
            .is_err(),
        "a reason on a comment that is not hidden"
    );
    let hits: i64 = conn
        .query_row(
            "SELECT count(*) FROM issue_comment_fts WHERE issue_comment_fts MATCH 'findable'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(hits, 1);

    // Triage decisions: a snooze has an end, a staged decision writes.
    for bad in [
        "INSERT INTO issue_triage (issue_id, kind, seq, decided_at_ms) VALUES ('issue:gh:7:4', 'snooze', 1, 1)",
        "INSERT INTO issue_triage (issue_id, kind, seq, decided_at_ms, until_ms, writes_json) VALUES ('issue:gh:7:4', 'staged', 1, 1, NULL, '[]')",
        "INSERT INTO issue_triage (issue_id, kind, seq, decided_at_ms, until_ms) VALUES ('pr:gh:7:4', 'snooze', 1, 1, 5)",
        "INSERT INTO issue_triage (issue_id, kind, seq, decided_at_ms, until_ms, writes_json) VALUES ('issue:gh:7:4', 'snooze', 1, 1, 5, '[{}]')",
    ] {
        assert!(conn.execute_batch(bad).is_err(), "{bad}");
    }
    conn.execute_batch(
        "INSERT INTO issue_triage (issue_id, kind, seq, decided_at_ms, until_ms)
           VALUES ('issue:gh:7:4', 'snooze', 1, 1, 5);
         INSERT INTO issue_triage (issue_id, kind, seq, decided_at_ms, writes_json)
           VALUES ('issue:gh:7:4', 'staged', 2, 1, '[{\"close\":\"NOT_PLANNED\"}]');",
    )
    .unwrap();
}

/// NEX-421: a cache from before step 74 gains the issue tables and keeps
/// its rows.
#[tokio::test]
async fn a_step_73_cache_upgrades_to_issues() {
    let dir = Dir::new("issue-schema-upgrade");
    let path = Cache::file_path(&dir.0, &owner(1, "repo").account);
    {
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "kept", 5)]))
            .await
            .unwrap();
    }
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(UNDO_76).unwrap();
    conn.execute_batch(UNDO_75).unwrap();
    conn.execute_batch(UNDO_74).unwrap();
    conn.execute_batch("PRAGMA user_version = 73;").unwrap();
    drop(conn);
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let view = cache.section("is:pr s".into(), 10).await.unwrap();
    drop(cache);
    wait_until_closed(&path);
    let conn = Connection::open(&path).unwrap();
    let tables: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name IN
               ('issues', 'issue_fixes', 'issue_bodies', 'issue_details', 'issue_comments',
                'issue_members', 'issue_triage', 'issue_fts', 'issue_comment_fts')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 9);
    let prs: i64 = conn
        .query_row("SELECT count(*) FROM pull_requests", [], |r| r.get(0))
        .unwrap();
    assert_eq!(prs, 1, "{view:?}");
}

/// Issues in the cache (NEX-421, rule 74).
mod issues {
    use super::*;
    use crate::issues::{
        Actor, ClosedBy, Closer, Dependencies, FixPr, Fixes, IssueComment, IssueDetailRecord,
        IssueLink, IssueLinkRepo, IssueRecord, IssueSearch, StateReason, SubIssues, TabFetch,
        Timeline, TimelineItem,
    };
    use ngt_proto::{AuthorKind, IssueId, IssueState};

    pub(super) fn issue(repo: u64, number: u64, updated: i64) -> IssueRecord {
        IssueRecord {
            repo: RepoRecord {
                db_id: repo,
                node_id: format!("R_{repo}"),
                full_name: format!("org/repo{repo}"),
                is_private: false,
            },
            number,
            node_id: format!("I_{repo}_{number}"),
            title: format!("issue {number}"),
            body: Some(format!("body of {number}")),
            state: IssueState::Closed,
            state_reason: Some(StateReason::Completed),
            state_reason_known: true,
            issue_type: Some(Some("Bug".into())),
            fields: Some(crate::issues::IssueFields::default()),
            author_login: Some("reporter".into()),
            author_kind: AuthorKind::User,
            author_association: "NONE".into(),
            labels: vec![Label {
                name: "bug".into(),
                color: "d73a4a".into(),
            }],
            labels_total: 101,
            assignees: vec![Actor {
                login: "copilot-swe-agent".into(),
                kind: AuthorKind::Bot,
            }],
            assignees_total: 2,
            comments_total: Some(3),
            thumbs_up: Some(0),
            sub_issues: Some(SubIssues {
                total: 7,
                completed: 3,
            }),
            dependencies: Some(Dependencies {
                blocked_by_open: 1,
                blocked_by_total: 2,
                blocking_open: 0,
                blocking_total: 0,
            }),
            parent: Some(Some(IssueLink {
                repo_db_id: repo,
                full_name: format!("org/repo{repo}"),
                number: 1,
            })),
            duplicate_of: Some(None),
            created_at_ms: 1_000,
            updated_at_ms: updated,
            host_updated_at: "2026-11-16T00:00:00Z".into(),
            closed_at_ms: Some(updated),
            fixes: Some(Fixes {
                total: 2,
                prs: vec![FixPr {
                    title: None,
                    node_id: format!("PR_{number}"),
                    repo: IssueLinkRepo {
                        db_id: repo,
                        full_name: format!("org/repo{repo}"),
                    },
                    number: number + 1,
                    state: PrState::Merged,
                    is_draft: false,
                    created_at_ms: 1_500,
                    merged_at_ms: Some(2_000),
                    merge_oid: Some("a".repeat(40)),
                    review_decision: Some(ReviewDecision::Approved),
                    review_known: true,
                    ci_state: Some(CiState::Success),
                    ci_known: true,
                    author_login: Some("alice".into()),
                    author_kind: AuthorKind::User,
                }],
            }),
            closer: Some(Closer {
                by: ClosedBy::Pr {
                    pr: IssueLink {
                        repo_db_id: repo,
                        full_name: format!("org/repo{repo}"),
                        number: number + 1,
                    },
                },
                at_ms: Some(updated),
                actor: Some(Actor {
                    login: "alice".into(),
                    kind: AuthorKind::User,
                }),
                reason: Some("COMPLETED".into()),
            }),
        }
    }

    pub(super) fn tab(
        key: &str,
        started: i64,
        complete: bool,
        issues: Vec<IssueRecord>,
    ) -> TabFetch {
        TabFetch {
            tab_key: key.into(),
            started_ms: started,
            finished_ms: started + 10,
            search: IssueSearch {
                total: issues.len() as u64,
                issues,
                complete,
                hidden: None,
                read_all: complete,
            },
        }
    }

    pub(super) fn id(repo: u64, number: u64) -> IssueId {
        IssueId {
            host: Host::github_com(),
            repo_db_id: repo,
            number,
        }
    }

    async fn numbers(cache: &Cache, key: &str) -> Vec<u64> {
        let mut n: Vec<u64> = cache
            .issue_tab(key.into(), 100)
            .await
            .unwrap()
            .issues
            .iter()
            .map(|i| i.record.number)
            .collect();
        n.sort();
        n
    }

    pub(super) fn open(name: &str) -> (Dir, Cache) {
        let dir = Dir::new(name);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        (dir, cache)
    }

    /// What a read gave reads back the same, every part, and a part not
    /// read reads back as not read, never as none or 0.
    #[tokio::test]
    async fn a_tab_read_reads_back_as_written() {
        let (_dir, cache) = open("issues-round-trip");
        let full = issue(1, 10, 5_000);
        let mut bare = issue(1, 11, 5_000);
        bare.state = IssueState::Open;
        bare.state_reason = None;
        bare.state_reason_known = false;
        bare.closed_at_ms = None;
        bare.closer = None;
        bare.issue_type = None;
        bare.sub_issues = None;
        bare.dependencies = None;
        bare.parent = None;
        bare.duplicate_of = None;
        bare.fixes = None;
        bare.comments_total = None;
        bare.thumbs_up = None;
        bare.author_login = None;
        bare.author_kind = AuthorKind::Unknown;
        // Each issue reads back its own closing PRs.
        let other = issue(1, 13, 4_000);
        let stored = cache
            .record_issue_tab(tab(
                "t",
                100,
                true,
                vec![full.clone(), bare.clone(), other.clone()],
            ))
            .await
            .unwrap();
        assert_eq!(stored.inserted, 3);
        let view = cache.issue_tab("t".into(), 10).await.unwrap();
        let got: Vec<&IssueRecord> = view.issues.iter().map(|i| &i.record).collect();
        assert_eq!(got, [&bare, &full, &other], "newest first, ties by key");
        assert_eq!(view.issues[1].fixes_at_ms, Some(100));
        assert_eq!(view.issues[0].fixes_at_ms, None, "fixes not read");
        assert!(view.issues[1].record.fixes.as_ref().unwrap().more());
        let sync = view.sync.unwrap();
        assert_eq!(
            (sync.last_synced_at_ms, sync.complete, sync.total),
            (Some(100), Some(true), Some(3))
        );
        assert_eq!(cache.issue(id(1, 10)).await.unwrap().unwrap().record, full);
        // An open issue never keeps a closer, even when a read gives one
        // (its last close event is from before a reopen).
        let mut reopened = issue(1, 12, 5_000);
        reopened.state = IssueState::Open;
        reopened.state_reason = Some(StateReason::Reopened);
        reopened.closed_at_ms = None;
        cache
            .record_issue_tab(tab("u", 100, true, vec![reopened]))
            .await
            .unwrap();
        let r = cache.issue(id(1, 12)).await.unwrap().unwrap().record;
        assert_eq!(r.closer, None);
    }

    /// Rules 6 and 74: only a complete read drops members, by set
    /// difference; a dropped member keeps its row; a read that started
    /// before the last stored one changes no membership.
    #[tokio::test]
    async fn a_tab_drops_members_only_after_a_complete_read() {
        let (_dir, cache) = open("issues-prune-members");
        let rows = |n: &[u64]| n.iter().map(|n| issue(1, *n, 5_000)).collect::<Vec<_>>();
        cache
            .record_issue_tab(tab("t", 100, true, rows(&[1, 2, 3])))
            .await
            .unwrap();
        cache
            .record_issue_tab(tab("t", 200, false, rows(&[1])))
            .await
            .unwrap();
        assert_eq!(numbers(&cache, "t").await, [1, 2, 3], "a partial read");
        let r = cache
            .record_issue_tab(tab("t", 150, true, rows(&[1])))
            .await
            .unwrap();
        assert!(r.outdated);
        assert_eq!(numbers(&cache, "t").await, [1, 2, 3], "an older read");
        let r = cache
            .record_issue_tab(tab("t", 300, true, rows(&[1])))
            .await
            .unwrap();
        assert_eq!(r.members_removed, 2);
        assert_eq!(numbers(&cache, "t").await, [1]);
        assert!(cache.issue(id(1, 3)).await.unwrap().is_some(), "row stays");
    }

    /// Rule 3 for issues: an older `updatedAt` never overwrites newer
    /// facts, the closing PRs too (review of NEX-422: a read that started
    /// later can answer older). Among reads of one update the closing PRs
    /// follow the read's start, as CI does: CI and merges move no
    /// `updatedAt`.
    #[tokio::test]
    async fn older_news_keeps_the_newer_row() {
        let (_dir, cache) = open("issues-older");
        let mut new = issue(1, 1, 9_000);
        new.title = "new title".into();
        cache
            .record_issue_tab(tab("t", 100, true, vec![new]))
            .await
            .unwrap();
        let mut old = issue(1, 1, 8_000);
        old.title = "old title".into();
        old.fixes.as_mut().unwrap().prs[0].ci_state = Some(CiState::Failure);
        let r = cache
            .record_issue_tab(tab("t", 200, true, vec![old]))
            .await
            .unwrap();
        assert_eq!(r.skipped_older, 1);
        let stored = cache.issue(id(1, 1)).await.unwrap().unwrap();
        assert_eq!(stored.record.title, "new title");
        assert_eq!(
            stored.record.fixes.unwrap().prs[0].ci_state,
            Some(CiState::Success),
            "an older update keeps the stored closing PRs"
        );
        assert_eq!(stored.fixes_at_ms, Some(100));
        // The same update read later: its CI wins.
        let mut later = issue(1, 1, 9_000);
        later.fixes.as_mut().unwrap().prs[0].ci_state = Some(CiState::Failure);
        cache
            .record_issue_tab(tab("t", 300, true, vec![later]))
            .await
            .unwrap();
        let stored = cache.issue(id(1, 1)).await.unwrap().unwrap();
        assert_eq!(
            stored.record.fixes.unwrap().prs[0].ci_state,
            Some(CiState::Failure),
            "the later read's CI"
        );
        assert_eq!(stored.fixes_at_ms, Some(300));
        // A read of the same update that started earlier never replaces
        // the fixes.
        let mut earlier = issue(1, 1, 9_000);
        earlier.fixes.as_mut().unwrap().total = 9;
        cache
            .record_issue_tab(tab("t", 250, false, vec![earlier]))
            .await
            .unwrap();
        let stored = cache.issue(id(1, 1)).await.unwrap().unwrap();
        assert_eq!(stored.record.fixes.unwrap().total, 2);
    }

    /// NEX-422: a page of a tab's walk shows its issues before the walk
    /// ends, and claims no sync: a walk that fails after it keeps the
    /// page's rows and the sync state it found. A page of a walk that
    /// started before the last stored read changes nothing.
    #[tokio::test]
    async fn a_tab_page_shows_its_rows_and_claims_no_sync() {
        let (_dir, cache) = open("issues-page");
        let stored = cache
            .record_issue_tab_page(
                "t".into(),
                100,
                vec![issue(1, 1, 5_000), issue(1, 2, 5_000)],
            )
            .await
            .unwrap();
        assert!(stored);
        assert_eq!(numbers(&cache, "t").await, [1, 2]);
        let e = Error::Network {
            host: "github.com".into(),
            message: "timed out".into(),
        };
        cache
            .record_issue_tab_failure("t".into(), 100, &e, Some(200))
            .await
            .unwrap();
        let view = cache.issue_tab("t".into(), 10).await.unwrap();
        assert_eq!(view.issues.len(), 2, "the failed walk keeps the page");
        let sync = view.sync.unwrap();
        assert_eq!(sync.last_synced_at_ms, None, "a page is no sync");
        assert!(sync.last_error.is_some());
        let counted = || async {
            let sizes = cache.issue_tab_sizes(vec!["t".into()]).await.unwrap();
            sizes[0].rows()
        };
        assert_eq!(counted().await, 0, "no whole read: no count");
        // A whole read at 300 drops #2.
        cache
            .record_issue_tab(tab("t", 300, true, vec![issue(1, 1, 6_000)]))
            .await
            .unwrap();
        assert_eq!(counted().await, 1);
        // Second review: a page of a walk from 400 that then fails shows
        // its rows, and the count stays the last whole read's.
        assert!(
            cache
                .record_issue_tab_page(
                    "t".into(),
                    400,
                    vec![issue(1, 1, 7_000), issue(1, 3, 7_000)]
                )
                .await
                .unwrap()
        );
        cache
            .record_issue_tab_failure("t".into(), 400, &e, Some(500))
            .await
            .unwrap();
        assert_eq!(numbers(&cache, "t").await, [1, 3]);
        assert_eq!(counted().await, 1, "the count of the last whole read");
        // Third review: so does a page of a walk that starts long after the
        // whole read, past the clock-step window.
        let late = 300 + 2 * crate::time::CLOCK_STEP_MS;
        assert!(
            cache
                .record_issue_tab_page("t".into(), late, vec![issue(1, 4, 7_000)])
                .await
                .unwrap()
        );
        assert_eq!(counted().await, 1, "a page hours later does not count");
        cache
            .record_issue_tab(tab(
                "t",
                600,
                true,
                vec![issue(1, 1, 7_000), issue(1, 3, 7_000)],
            ))
            .await
            .unwrap();
        assert_eq!(counted().await, 2);
        // A whole read at 700 drops #3; a late page of a walk from 250
        // brings neither #2 back nor an older #1.
        cache
            .record_issue_tab(tab("t", 700, true, vec![issue(1, 1, 7_000)]))
            .await
            .unwrap();
        let mut old = issue(1, 1, 5_000);
        old.title = "old title".into();
        let stored = cache
            .record_issue_tab_page("t".into(), 250, vec![old, issue(1, 2, 5_000)])
            .await
            .unwrap();
        assert!(!stored);
        assert_eq!(numbers(&cache, "t").await, [1]);
        let one = cache.issue(id(1, 1)).await.unwrap().unwrap();
        assert_eq!(
            (one.record.title.as_str(), one.record.updated_at_ms),
            ("issue 1", 7_000)
        );
    }

    /// A failed read changes and removes nothing; a rejected record rolls
    /// the whole read back, members and sync time too.
    #[tokio::test]
    async fn a_failed_or_rejected_read_changes_nothing() {
        let (dir, cache) = open("issues-failure");
        cache
            .record_issue_tab(tab(
                "t",
                100,
                true,
                vec![issue(1, 1, 5_000), issue(1, 2, 5_000)],
            ))
            .await
            .unwrap();
        let before = cache.issue_tab("t".into(), 10).await.unwrap();
        let limited = Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 60,
        };
        cache
            .record_issue_tab_failure("t".into(), 200, &limited, Some(60_200))
            .await
            .unwrap();
        let after = cache.issue_tab("t".into(), 10).await.unwrap();
        assert_eq!(after.issues, before.issues);
        let sync = after.sync.unwrap();
        assert_eq!(sync.last_synced_at_ms, Some(100));
        assert_eq!(sync.next_allowed_at_ms, Some(60_200));
        assert_eq!(sync.last_error.unwrap().code, "rate_limited");

        let mut bad = issue(1, 3, 6_000);
        bad.author_association = String::new();
        let err = cache
            .record_issue_tab(tab("t", 300, true, vec![issue(1, 9, 6_000), bad]))
            .await;
        assert!(err.is_err());
        let after_bad = cache.issue_tab("t".into(), 10).await.unwrap();
        assert_eq!(after_bad.issues, before.issues, "rolled back");
        assert_eq!(after_bad.sync.unwrap().last_synced_at_ms, Some(100));
        drop(cache);
        let path = Cache::file_path(&dir.0, &owner(1, "repo").account);
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        let n: i64 = conn
            .query_row("SELECT count(*) FROM issues WHERE number = 9", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(n, 0);
    }

    /// ADR 0034: a transfer gives the issue a new repo and number. The
    /// old row keeps its last data and gets `moved_to`. A read for one
    /// issue that the host answers with another marks the row asked for
    /// only when the answer names a transfer from its repo: a renamed or
    /// reused repo name gives an unrelated issue (review of NEX-421).
    #[tokio::test]
    async fn a_transferred_issue_marks_its_old_row() {
        let (_dir, cache) = open("issues-moved");
        cache
            .record_issue_tab(tab("t", 100, true, vec![issue(1, 5, 5_000)]))
            .await
            .unwrap();
        // The same node ID, now in repo 2 as #40.
        let mut moved = issue(2, 40, 6_000);
        moved.node_id = "I_1_5".into();
        cache
            .record_issue_tab(tab("t", 200, true, vec![moved]))
            .await
            .unwrap();
        let old = cache.issue(id(1, 5)).await.unwrap().unwrap();
        assert_eq!(old.moved_to, Some(id(2, 40)));
        assert_eq!(old.record.title, "issue 5", "keeps its last data");
        // The preview names its new place, never its ID (review of
        // NEX-422).
        let preview = cache.issue_preview(id(1, 5)).await.unwrap().unwrap();
        assert_eq!(preview.moved_ref.as_deref(), Some("org/repo2#40"));
        assert_eq!(
            cache.issue(id(2, 40)).await.unwrap().unwrap().moved_to,
            None
        );
        assert_eq!(numbers(&cache, "t").await, [40]);
        // A later read of the old ref (the search index lags) with the
        // same `updatedAt` stores, and the old row stays moved.
        cache
            .record_issue_tab(tab("v", 250, true, vec![issue(1, 5, 5_000)]))
            .await
            .unwrap();
        let old = cache.issue(id(1, 5)).await.unwrap().unwrap();
        assert_eq!(old.moved_to, Some(id(2, 40)));

        // Another issue, with no transfer from the asked repo: its own
        // row; the row asked for stays live and whole.
        cache
            .record_issue_tab(tab("u", 300, true, vec![issue(3, 7, 5_000)]))
            .await
            .unwrap();
        let before = cache.issue(id(3, 7)).await.unwrap().unwrap();
        let answer = |transferred_from: Vec<u64>| IssueDetailRecord {
            issue: issue(4, 70, 7_000),
            comments: vec![],
            comments_total: 0,
            older: false,
            timeline: Timeline::default(),
            transferred_from,
        };
        cache
            .record_issue_detail(400, answer(vec![9]), Some(id(3, 7)))
            .await
            .unwrap();
        assert_eq!(cache.issue(id(3, 7)).await.unwrap().unwrap(), before);
        assert!(cache.issue(id(4, 70)).await.unwrap().is_some());

        // A changed node ID, and the answer names a transfer from repo 3.
        cache
            .record_issue_detail(500, answer(vec![9, 3]), Some(id(3, 7)))
            .await
            .unwrap();
        let old = cache.issue(id(3, 7)).await.unwrap().unwrap();
        assert_eq!(old.moved_to, Some(id(4, 70)));
        assert_eq!(old.record, before.record, "keeps its last data");
    }

    fn comment(node: &str, body: &str, at: i64) -> IssueComment {
        IssueComment {
            node_id: node.into(),
            author_login: Some("maintainer".into()),
            author_kind: AuthorKind::User,
            author_association: "MEMBER".into(),
            body: body.into(),
            created_at_ms: at,
            updated_at_ms: at,
            is_minimized: false,
            minimized_reason: None,
        }
    }

    /// A detail read is one snapshot: it replaces the comments and the
    /// timeline whole, unless the stored one is from a later read.
    #[tokio::test]
    async fn a_detail_read_replaces_the_conversation_whole() {
        let (_dir, cache) = open("issues-detail");
        let timeline = Timeline {
            total: 3,
            items: vec![TimelineItem {
                kind: "labeled".into(),
                at_ms: 1_200,
                actor: Some(Actor {
                    login: "maintainer".into(),
                    kind: AuthorKind::User,
                }),
                subject: Some("bug".into()),
            }],
        };
        let detail = |comments: Vec<IssueComment>| IssueDetailRecord {
            issue: issue(1, 1, 5_000),
            comments_total: comments.len() as u64 + 4,
            comments,
            older: true,
            timeline: timeline.clone(),
            transferred_from: vec![],
        };
        cache
            .record_issue_detail(
                100,
                detail(vec![comment("C1", "first", 1), comment("C2", "second", 2)]),
                None,
            )
            .await
            .unwrap();
        let mut hidden = comment("C3", "spam here", 3);
        hidden.is_minimized = true;
        hidden.minimized_reason = Some("spam".into());
        cache
            .record_issue_detail(
                200,
                detail(vec![comment("C2", "second, edited", 2), hidden.clone()]),
                None,
            )
            .await
            .unwrap();
        let stored = cache.issue_detail(id(1, 1)).await.unwrap().unwrap();
        assert_eq!(
            stored.comments,
            [comment("C2", "second, edited", 2), hidden]
        );
        assert_eq!((stored.comments_total, stored.older), (6, true));
        assert_eq!(stored.timeline, timeline);
        // An earlier-started read stored later changes nothing.
        cache
            .record_issue_detail(150, detail(vec![comment("C9", "stale", 9)]), None)
            .await
            .unwrap();
        let again = cache.issue_detail(id(1, 1)).await.unwrap().unwrap();
        assert_eq!(again.comments, stored.comments);
        assert_eq!(again.fetched_at_ms, 200);
        assert!(cache.issue_detail(id(1, 2)).await.unwrap().is_none());
    }

    /// NEX-423: a read of an issue's links stores each related issue as a
    /// row and the links as one snapshot, which only a later-started read
    /// replaces; the page reads them back with their rows, the parent's
    /// row, the parsed comments and each fix's title.
    #[tokio::test]
    async fn an_issue_page_reads_its_links_and_their_rows() {
        use crate::issues::{IssueRelated, Related};
        let (_dir, cache) = open("issue-view-page");
        let mut own = issue(1, 5, 5_000);
        own.fixes.as_mut().unwrap().prs[0].title = Some("Fix the race".into());
        cache
            .record_issue_detail(
                100,
                IssueDetailRecord {
                    issue: own,
                    comments_total: 1,
                    comments: vec![comment("C1", "**bold** reply", 3_000)],
                    older: false,
                    timeline: Timeline::default(),
                    transferred_from: vec![],
                },
                None,
            )
            .await
            .unwrap();
        // No links read yet: `None`, never "no sub-issues".
        let page = cache
            .issue_page(id(1, 5), Default::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(page.related, None);
        assert_eq!(page.comment_docs.len(), 1);
        assert_eq!(
            page.issue.record.fixes.as_ref().unwrap().prs[0]
                .title
                .as_deref(),
            Some("Fix the race")
        );
        let related = |subs: Vec<IssueRecord>, total: u64| IssueRelated {
            sub_issues: Related {
                total,
                issues: subs,
            },
            blocked_by: Some(Related {
                total: 1,
                issues: vec![issue(3, 30, 4_000)],
            }),
            parent: Some(issue(1, 1, 4_000)),
        };
        cache
            .record_issue_related(
                200,
                id(1, 5),
                related(vec![issue(1, 20, 4_000), issue(2, 21, 4_000)], 3),
            )
            .await
            .unwrap();
        let page = cache
            .issue_page(id(1, 5), Default::default())
            .await
            .unwrap()
            .unwrap();
        let r = page.related.clone().unwrap();
        assert_eq!(r.fetched_at_ms, 200);
        assert_eq!(r.sub_issues.total, 3);
        let subs: Vec<(u64, Option<u64>)> = r
            .sub_issues
            .issues
            .iter()
            .map(|(l, row)| (l.number, row.as_ref().map(|s| s.record.number)))
            .collect();
        assert_eq!(subs, [(20, Some(20)), (21, Some(21))]);
        let blocked = r.blocked_by.unwrap();
        assert_eq!((blocked.total, blocked.issues[0].0.number), (1, 30));
        assert_eq!(page.parent.map(|p| p.record.number), Some(1));
        // An earlier-started read stored later changes nothing.
        cache
            .record_issue_related(150, id(1, 5), related(Vec::new(), 0))
            .await
            .unwrap();
        let again = cache
            .issue_page(id(1, 5), Default::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(again.related.unwrap().sub_issues.issues.len(), 2);
        // A later one replaces the snapshot whole; the rows stay rows.
        cache
            .record_issue_related(300, id(1, 5), related(vec![issue(2, 21, 4_000)], 1))
            .await
            .unwrap();
        let later = cache
            .issue_page(id(1, 5), Default::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(later.related.unwrap().sub_issues.issues.len(), 1);
        assert!(cache.issue(id(1, 20)).await.unwrap().is_some());
        // An issue not in the cache stores no links.
        cache
            .record_issue_related(400, id(9, 9), related(Vec::new(), 0))
            .await
            .unwrap();
        assert!(
            cache
                .issue_page(id(9, 9), Default::default())
                .await
                .unwrap()
                .is_none()
        );
    }

    /// Step 79 (NEX-423) upgrades a cache in place: a stored fix keeps
    /// its row with no title (not read, never an empty one), and the
    /// links table comes.
    #[tokio::test]
    async fn step_79_upgrades_in_place() {
        let dir = Dir::new("issue-links-upgrade");
        let path = {
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            cache
                .record_issue_tab(tab("t", 100, true, vec![issue(1, 5, 5_000)]))
                .await
                .unwrap();
            cache.path().to_owned()
        };
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(UNDO_79).unwrap();
        conn.execute_batch("PRAGMA user_version = 78;").unwrap();
        drop(conn);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let stored = cache.issue(id(1, 5)).await.unwrap().unwrap();
        let fix = &stored.record.fixes.as_ref().unwrap().prs[0];
        assert_eq!((fix.number, fix.title.as_deref()), (6, None));
        let page = cache
            .issue_page(id(1, 5), Default::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(page.related, None);
    }

    /// Step 81 (#613) upgrades a cache in place: stored rows stay, and
    /// the landed PRs' closing links start empty (not read, never none).
    #[tokio::test]
    async fn step_81_upgrades_in_place() {
        let dir = Dir::new("landed-closes-upgrade");
        let path = {
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            cache
                .record_issue_tab(tab("t", 100, true, vec![issue(1, 5, 5_000)]))
                .await
                .unwrap();
            cache.path().to_owned()
        };
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(UNDO_81).unwrap();
        conn.execute_batch("PRAGMA user_version = 80;").unwrap();
        drop(conn);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        assert!(cache.issue(id(1, 5)).await.unwrap().is_some());
        let rows: i64 = cache
            .call(|c| {
                c.query_row("SELECT count(*) FROM landed_pr_closes", [], |r| r.get(0))
                    .map_err(|e| Error::cache("read", e))
            })
            .await
            .unwrap();
        assert_eq!(rows, 0);
    }

    /// Step 80 (NEX-426) upgrades a cache in place: a stored issue keeps
    /// its row with its fields not known (not read, never none), and a
    /// read after the upgrade stores them.
    #[tokio::test]
    async fn step_80_upgrades_in_place() {
        let dir = Dir::new("issue-fields-upgrade");
        let path = {
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            cache
                .record_issue_tab(tab("t", 100, true, vec![issue(1, 5, 5_000)]))
                .await
                .unwrap();
            cache.path().to_owned()
        };
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(UNDO_80).unwrap();
        conn.execute_batch("PRAGMA user_version = 79;").unwrap();
        drop(conn);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let stored = cache.issue(id(1, 5)).await.unwrap().unwrap();
        assert_eq!(stored.record.fields, None);
        let mut read = issue(1, 5, 5_000);
        read.fields = Some(crate::issues::IssueFields {
            total: 2,
            items: vec![crate::issues::IssueField {
                name: "Priority".into(),
                kind: crate::issues::FieldKind::SingleSelect,
                values: vec!["P1".into()],
            }],
        });
        cache
            .record_issue_tab(tab("t", 200, true, vec![read.clone()]))
            .await
            .unwrap();
        let stored = cache.issue(id(1, 5)).await.unwrap().unwrap();
        assert_eq!(stored.record.fields, read.fields);
        // The schema refuses fields that count fewer than it lists.
        let bad = cache
            .call(|c| {
                c.execute(
                    r#"UPDATE issues SET fields_json = '{"total":0,"items":[{"name":"x"}]}'"#,
                    [],
                )
                .map_err(|e| Error::cache("write", e))
            })
            .await;
        assert!(bad.is_err());
    }

    /// #614: a read that did not ask for the issue fields (a GitHub
    /// Enterprise Server whose version ngt cannot read now, or a wait
    /// after `/meta` failed) keeps the stored fields: it says nothing
    /// about them. A read that asked writes what it read, also none.
    #[tokio::test]
    async fn a_read_without_fields_keeps_the_stored_fields() {
        let (_dir, cache) = open("issue-fields-kept");
        let mut read = issue(1, 5, 5_000);
        read.fields = Some(crate::issues::IssueFields {
            total: 1,
            items: vec![crate::issues::IssueField {
                name: "Priority".into(),
                kind: crate::issues::FieldKind::SingleSelect,
                values: vec!["P1".into()],
            }],
        });
        cache
            .record_issue_tab(tab("t", 200, true, vec![read.clone()]))
            .await
            .unwrap();
        let mut later = issue(1, 5, 6_000);
        later.title = "a newer title".into();
        later.fields = None;
        cache
            .record_issue_tab(tab("t", 300, true, vec![later]))
            .await
            .unwrap();
        let stored = cache.issue(id(1, 5)).await.unwrap().unwrap();
        assert_eq!(stored.record.title, "a newer title");
        assert_eq!(stored.record.fields, read.fields);
        // A read that asked and found none clears them.
        let mut none = issue(1, 5, 7_000);
        none.fields = Some(crate::issues::IssueFields::default());
        cache
            .record_issue_tab(tab("t", 400, true, vec![none]))
            .await
            .unwrap();
        let stored = cache.issue(id(1, 5)).await.unwrap().unwrap();
        assert_eq!(
            stored.record.fields,
            Some(crate::issues::IssueFields::default())
        );
    }

    /// NEX-426: `:next` reads its two issue searches (the default tabs'
    /// keys) and the stored details of the mentioned issues in its one
    /// read; a detail keeps the issue's update as its read saw it, and
    /// the lane comes from those rows. A later update makes the stored
    /// comments not the newest: the ask is then not known.
    #[tokio::test]
    async fn next_reads_the_issue_lane_from_the_store() {
        use crate::next::IssueSource;
        let (_dir, cache) = open("next-issue-lane");
        let open_issue = |number: u64, updated: i64| {
            let mut i = issue(1, number, updated);
            i.state = IssueState::Open;
            i.state_reason = None;
            i.closed_at_ms = None;
            i.closer = None;
            i
        };
        // Assigned: my PR that closes it failed CI.
        let mut assigned = open_issue(5, 5_000);
        let fixes = assigned.fixes.as_mut().unwrap();
        fixes.total = 1;
        let pr = &mut fixes.prs[0];
        pr.state = PrState::Open;
        (pr.merged_at_ms, pr.merge_oid) = (None, None);
        pr.ci_state = Some(CiState::Failure);
        pr.author_login = Some("user1".into());
        // Mentioned: lena asked me in a comment.
        let mentioned = open_issue(6, 6_000);
        for (source, issues) in [
            (IssueSource::Assigned, vec![assigned]),
            (IssueSource::Mentioned, vec![mentioned.clone()]),
        ] {
            cache
                .record_issue_tab(tab(&source.tab().key, 100, true, issues))
                .await
                .unwrap();
        }
        let mut ask = comment("C1", "@user1 can you check?", 5_500);
        ask.author_login = Some("lena".into());
        let detail = IssueDetailRecord {
            issue: mentioned.clone(),
            comments: vec![ask],
            comments_total: 1,
            older: false,
            timeline: Timeline::default(),
            transferred_from: vec![],
        };
        cache.record_issue_detail(200, detail, None).await.unwrap();
        let inputs = cache.next_inputs(100).await.unwrap();
        assert_eq!(
            inputs
                .issues
                .syncs
                .iter()
                .map(|(s, _)| *s)
                .collect::<Vec<_>>(),
            IssueSource::ALL
        );
        assert!(inputs.issues.syncs.iter().all(|(_, s)| s.is_some()));
        let stored = &inputs.issues.details[&id(1, 6)];
        assert_eq!(stored.issue_updated_ms, Some(6_000));
        let q = crate::next::derive(inputs, 10_000);
        let rows: Vec<(u64, Vec<&str>)> = q
            .issues
            .iter()
            .map(|r| (r.issue.record.number, r.codes()))
            .collect();
        assert_eq!(rows, [(6, vec!["asked"]), (5, vec!["fix_ci_failed"])]);
        assert_eq!(q.issue_unknown, crate::next::IssueUnknown::default());
        // A newer update than the detail saw: the ask is not known.
        cache
            .record_issue_tab(tab(
                &IssueSource::Mentioned.tab().key,
                300,
                true,
                vec![open_issue(6, 7_000)],
            ))
            .await
            .unwrap();
        let q = crate::next::derive(cache.next_inputs(100).await.unwrap(), 10_000);
        assert_eq!(q.issues.len(), 1);
        assert_eq!((q.issue_unknown.asks, q.issue_unknown.issues), (1, 1));
    }

    /// Retention: an issue in no tab leaves after 30 days without a read,
    /// with its body, comments and their search terms; a member stays.
    #[tokio::test]
    async fn the_prune_drops_old_issues_in_no_tab() {
        let (_dir, cache) = open("issues-retention");
        let mut gone = issue(1, 2, 500);
        gone.body = Some("zebraquartz body".into());
        cache
            .record_issue_tab(tab("t", 1_000, true, vec![issue(1, 1, 500), gone.clone()]))
            .await
            .unwrap();
        let detail = IssueDetailRecord {
            issue: gone,
            comments: vec![comment("C1", "plumquartz comment", 1)],
            comments_total: 1,
            older: false,
            timeline: Timeline::default(),
            transferred_from: vec![],
        };
        cache
            .record_issue_detail(1_000, detail, None)
            .await
            .unwrap();
        cache
            .record_issue_tab(tab("t", 2_000, true, vec![issue(1, 1, 500)]))
            .await
            .unwrap();
        async fn hits(cache: &Cache) -> Result<i64> {
            cache
                .call(|c| {
                    let mut n = 0_i64;
                    for (index, word) in [
                        ("issue_fts", "zebraquartz"),
                        ("issue_trigram", "zebraquartz"),
                        ("issue_comment_fts", "plumquartz"),
                        ("issue_comment_trigram", "plumquartz"),
                    ] {
                        n += c
                            .query_row(
                                &format!("SELECT count(*) FROM {index} WHERE {index} MATCH ?1"),
                                [word],
                                |r| r.get::<_, i64>(0),
                            )
                            .map_err(|e| Error::cache("search", e))?;
                    }
                    Ok(n)
                })
                .await
        }
        assert_eq!(hits(&cache).await.unwrap(), 4, "indexed before");
        let later = 2_000 + write::RETENTION_MS + 1;
        cache.prune(later, vec!["is:pr s".into()]).await.unwrap();
        assert!(cache.issue(id(1, 1)).await.unwrap().is_some());
        assert!(cache.issue(id(1, 2)).await.unwrap().is_none());
        assert_eq!(hits(&cache).await.unwrap(), 0, "its text left the indexes");
    }

    /// Doctor's check for times in the future covers the issue tables'
    /// own times (review of NEX-421).
    #[tokio::test]
    async fn doctor_sees_issue_times_in_the_future() {
        let (_dir, cache) = open("issues-future-times");
        let now = crate::time::now_ms();
        let ahead = now + 24 * 3600 * 1000;
        cache
            .record_issue_tab(tab("t", ahead, true, vec![issue(1, 1, 5_000)]))
            .await
            .unwrap();
        let detail = IssueDetailRecord {
            issue: issue(1, 1, 5_000),
            comments: vec![],
            comments_total: 0,
            older: false,
            timeline: Timeline::default(),
            transferred_from: vec![],
        };
        cache
            .record_issue_detail(ahead, detail, None)
            .await
            .unwrap();
        let path = cache.path().to_owned();
        drop(cache);
        wait_until_closed(&path);
        let found = inspect::inspect(&path, false, now)
            .unwrap()
            .integrity
            .future_times;
        let names: Vec<&str> = found.iter().map(|(n, _)| n.as_str()).collect();
        for want in [
            "issues.fetched_at_ms",
            "issues.fixes_at_ms",
            "issue_details.fetched_at_ms",
            "issue_members.last_seen_ms",
        ] {
            assert!(names.contains(&want), "{want}: {names:?}");
        }
    }

    /// A rate limit binds the account (NEX-52): a tab's hold holds the
    /// sections, a section's holds the tabs, and the world sync sees a
    /// tab's stored limit.
    #[tokio::test]
    async fn a_rate_limit_on_a_tab_holds_the_account() {
        let (_dir, cache) = open("issues-hold");
        cache
            .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "t", 5)]))
            .await
            .unwrap();
        cache
            .record_issue_tab(tab("t", 100, true, vec![issue(1, 1, 5)]))
            .await
            .unwrap();
        cache.hold_issue_tab("t".into(), 90_000).await.unwrap();
        let section = cache.section("s".into(), 0).await.unwrap().sync.unwrap();
        assert_eq!(section.next_allowed_at_ms, Some(90_000));
        cache.hold_sections("s".into(), 95_000).await.unwrap();
        let t = cache.issue_tab_status("t".into()).await.unwrap().unwrap();
        assert_eq!(t.next_allowed_at_ms, Some(95_000));
        let limited = Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 60,
        };
        cache
            .record_issue_tab_failure("t".into(), 200, &limited, Some(99_000))
            .await
            .unwrap();
        assert_eq!(cache.world_hold().await.unwrap(), Some(99_000));
    }
}

/// Issue tabs against a model (NEX-421, as ADR 0023's section model):
/// random host changes, read outcomes, late answers and clock steps run
/// against the tab store, and after each step the cache agrees with the
/// model and stays sound.
/// - A failed read changes no member and no row, and says it failed.
/// - A complete read makes the members exactly what the host listed.
/// - An incomplete read adds what it saw and drops nothing.
/// - A read that started before the last good one, by less than a clock
///   step, changes no member.
/// - A row's update time never goes back.
mod issue_model {
    use std::collections::{BTreeMap, BTreeSet};

    use proptest::prelude::*;

    use super::*;
    use crate::issues::{IssueRecord, IssueSearch, TabFetch};
    use crate::time::CLOCK_STEP_MS;

    const ISSUES: u64 = 6;
    const MINUTE: i64 = 60_000;
    const TAB: &str = "is:issue is:open assignee:@me";

    #[derive(Clone, Copy, Debug)]
    enum Outcome {
        Complete,
        /// Only the open issues whose bit is set come back.
        Incomplete {
            seen: u8,
        },
        Fails,
    }

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Open(u64),
        Close(u64),
        Touch(u64),
        Sync(Outcome),
        /// A complete read that started `minutes` ago, before the last
        /// `ago` host changes, and answers late with what it read then.
        LateSync {
            ago: usize,
            minutes: i64,
        },
        Wait {
            minutes: i64,
        },
        Back {
            minutes: i64,
        },
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            2 => (1..=ISSUES).prop_map(Step::Open),
            1 => (1..=ISSUES).prop_map(Step::Close),
            1 => (1..=ISSUES).prop_map(Step::Touch),
            5 => prop_oneof![
                3 => Just(Outcome::Complete),
                2 => any::<u8>().prop_map(|seen| Outcome::Incomplete { seen }),
                2 => Just(Outcome::Fails),
            ]
            .prop_map(Step::Sync),
            1 => (1usize..=3, 1i64..=14).prop_map(|(ago, minutes)| Step::LateSync { ago, minutes }),
            2 => (1i64..=90).prop_map(|minutes| Step::Wait { minutes }),
            1 => prop_oneof![Just(5i64), Just(20), Just(60)]
                .prop_map(|minutes| Step::Back { minutes }),
        ]
    }

    type Host = (BTreeMap<u64, bool>, BTreeMap<u64, i64>);

    #[derive(Debug, Default)]
    struct Model {
        now: i64,
        open: BTreeMap<u64, bool>,
        updated: BTreeMap<u64, i64>,
        history: Vec<Host>,
        members: BTreeSet<u64>,
        stored: BTreeMap<u64, i64>,
        last_synced: Option<i64>,
        last_attempt: Option<i64>,
        failed: bool,
    }

    fn late(started: i64, newest: Option<i64>) -> bool {
        newest.is_some_and(|last| started < last && last - started <= CLOCK_STEP_MS)
    }

    impl Model {
        fn changing(&mut self) {
            self.history.push((self.open.clone(), self.updated.clone()));
        }

        fn failed_at(&mut self, started: i64) {
            if !late(started, self.last_synced) && !late(started, self.last_attempt) {
                self.failed = true;
                self.last_attempt = Some(self.last_attempt.map_or(started, |a| a.max(started)));
            }
        }

        fn fetched(&mut self, started: i64, listed: &[(u64, i64)], complete: bool) {
            for (n, updated) in listed {
                let stored = self.stored.entry(*n).or_insert(i64::MIN);
                *stored = (*stored).max(*updated);
            }
            if late(started, self.last_synced) {
                return;
            }
            self.members.extend(listed.iter().map(|(n, _)| *n));
            if complete {
                self.members.retain(|n| listed.iter().any(|(m, _)| m == n));
            }
            self.last_synced = Some(started);
            if late(started, self.last_attempt) {
                self.last_attempt = self.last_attempt.max(Some(started));
            } else {
                self.last_attempt = Some(started);
                self.failed = false;
            }
        }
    }

    fn listed(host: &Host, seen: Option<u8>) -> Vec<(u64, i64)> {
        host.0
            .iter()
            .filter(|(n, open)| **open && seen.is_none_or(|s| s & (1 << (**n - 1)) != 0))
            .map(|(n, _)| (*n, host.1[n]))
            .collect()
    }

    fn record(n: u64, updated: i64) -> IssueRecord {
        IssueRecord {
            repo: RepoRecord {
                db_id: 1,
                node_id: "R_1".into(),
                full_name: "org/repo".into(),
                is_private: false,
            },
            number: n,
            node_id: format!("I_{n}"),
            title: format!("issue {n}"),
            body: Some(String::new()),
            state: ngt_proto::IssueState::Open,
            state_reason: None,
            state_reason_known: true,
            issue_type: None,
            fields: None,
            author_login: None,
            author_kind: ngt_proto::AuthorKind::Unknown,
            author_association: "NONE".into(),
            labels: vec![],
            labels_total: 0,
            assignees: vec![],
            assignees_total: 0,
            comments_total: Some(0),
            thumbs_up: None,
            sub_issues: None,
            dependencies: None,
            parent: None,
            duplicate_of: None,
            created_at_ms: 1,
            updated_at_ms: updated,
            host_updated_at: "2026-11-16T00:00:00Z".into(),
            closed_at_ms: None,
            // The fix as the host had it at that update: its number is
            // the update time, so a stored fix must match the stored
            // update (review of NEX-422).
            fixes: Some(crate::issues::Fixes {
                total: 1,
                prs: vec![crate::issues::FixPr {
                    title: None,
                    node_id: format!("PR_{updated}"),
                    repo: crate::issues::IssueLinkRepo {
                        db_id: 1,
                        full_name: "org/repo".into(),
                    },
                    number: u64::try_from(updated).unwrap(),
                    state: PrState::Open,
                    is_draft: false,
                    created_at_ms: 1,
                    merged_at_ms: None,
                    merge_oid: None,
                    review_decision: None,
                    review_known: false,
                    ci_state: None,
                    ci_known: false,
                    author_login: None,
                    author_kind: ngt_proto::AuthorKind::Unknown,
                }],
            }),
            closer: None,
        }
    }

    fn read(
        cache: &Cache,
        rt: &tokio::runtime::Runtime,
        started: i64,
        got: &[(u64, i64)],
        total: usize,
        complete: bool,
    ) {
        let fetch = TabFetch {
            tab_key: TAB.into(),
            started_ms: started,
            finished_ms: started,
            search: IssueSearch {
                issues: got.iter().map(|(n, u)| record(*n, *u)).collect(),
                complete,
                total: total as u64,
                hidden: None,
                read_all: complete,
            },
        };
        rt.block_on(cache.record_issue_tab(fetch)).unwrap();
    }

    fn run(steps: &[Step], case: u64) -> std::result::Result<(), TestCaseError> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = Dir::new(&format!("issue-model-{case}"));
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let mut model = Model {
            now: 1_800_000_000_000,
            ..Model::default()
        };
        let mut touched = 1_000;
        let mut max_now = model.now;
        for (i, step) in steps.iter().enumerate() {
            match *step {
                Step::Open(n) => {
                    model.changing();
                    model.open.insert(n, true);
                    touched += 1;
                    model.updated.entry(n).or_insert(touched);
                }
                Step::Close(n) => {
                    model.changing();
                    if let Some(open) = model.open.get_mut(&n) {
                        *open = false;
                    }
                }
                Step::Touch(n) => {
                    model.changing();
                    if model.updated.contains_key(&n) {
                        touched += 1;
                        model.updated.insert(n, touched);
                    }
                }
                Step::Wait { minutes } => model.now += minutes * MINUTE,
                Step::Back { minutes } => model.now -= minutes * MINUTE,
                Step::LateSync { ago, minutes } => {
                    let then = model
                        .history
                        .len()
                        .checked_sub(ago)
                        .map_or_else(Host::default, |at| model.history[at].clone());
                    let got = listed(&then, None);
                    let started = model.now - minutes * MINUTE;
                    read(&cache, &rt, started, &got, got.len(), true);
                    model.fetched(started, &got, true);
                }
                Step::Sync(outcome) => {
                    let started = model.now;
                    let host = (model.open.clone(), model.updated.clone());
                    let all = listed(&host, None);
                    match outcome {
                        Outcome::Fails => {
                            let e = Error::Network {
                                host: "github.com".into(),
                                message: "timed out".into(),
                            };
                            rt.block_on(cache.record_issue_tab_failure(
                                TAB.into(),
                                started,
                                &e,
                                Some(started + MINUTE),
                            ))
                            .unwrap();
                            model.failed_at(started);
                        }
                        Outcome::Complete => {
                            read(&cache, &rt, started, &all, all.len(), true);
                            model.fetched(started, &all, true);
                        }
                        Outcome::Incomplete { seen } => {
                            let got = listed(&host, Some(seen));
                            read(&cache, &rt, started, &got, all.len(), false);
                            model.fetched(started, &got, false);
                        }
                    }
                }
            }
            max_now = max_now.max(model.now);
            let view = rt.block_on(cache.issue_tab(TAB.into(), 100)).unwrap();
            let members: BTreeSet<u64> = view.issues.iter().map(|i| i.record.number).collect();
            prop_assert_eq!(
                &members,
                &model.members,
                "members after step {} ({:?})",
                i,
                step
            );
            for issue in &view.issues {
                prop_assert_eq!(
                    issue.record.updated_at_ms,
                    model.stored[&issue.record.number],
                    "update time of #{} after step {} ({:?})",
                    issue.record.number,
                    i,
                    step
                );
                let fix = issue
                    .record
                    .fixes
                    .as_ref()
                    .and_then(|f| f.prs.first())
                    .map(|p| p.number);
                prop_assert_eq!(
                    fix,
                    u64::try_from(issue.record.updated_at_ms).ok(),
                    "closing PRs of #{} after step {} ({:?})",
                    issue.record.number,
                    i,
                    step
                );
            }
            if let Step::Sync(_) | Step::LateSync { .. } = step {
                let error = view.sync.as_ref().and_then(|s| s.last_error.as_ref());
                prop_assert_eq!(
                    error.is_some(),
                    model.failed,
                    "error after step {} ({:?})",
                    i,
                    step
                );
            }
            let path = Cache::file_path(&dir.0, &owner(1, "repo").account);
            let info = crate::cache::inspect::inspect(&path, false, max_now).unwrap();
            prop_assert!(
                info.integrity.problems.is_empty(),
                "{:?}",
                info.integrity.problems
            );
            prop_assert!(
                info.integrity.broken_refs.is_empty(),
                "{:?}",
                info.integrity.broken_refs
            );
        }
        Ok(())
    }

    /// NEX-422: the case the model found. A read that started 16 minutes
    /// before the stored one, after a 5-minute step back, answered with an
    /// older update time; the clock step let it win. GitHub's `updatedAt`
    /// decides, as for a PR, for the closing PRs too (review of NEX-422).
    #[test]
    fn a_late_read_after_a_clock_step_keeps_the_newer_update() {
        let steps = [
            Step::Open(5),
            Step::Touch(5),
            Step::Sync(Outcome::Complete),
            Step::Open(1),
            Step::Back { minutes: 5 },
            Step::LateSync {
                ago: 2,
                minutes: 11,
            },
        ];
        run(&steps, u64::MAX).unwrap();
    }

    static CASE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    proptest! {
        // Each case opens a cache: 128 cases of up to 24 steps.
        #![proptest_config(ProptestConfig {
            cases: 128,
            ..ProptestConfig::default()
        })]
        #[test]
        fn issue_tab_sync_keeps_the_cache_true(steps in prop::collection::vec(step(), 1..24)) {
            let case = CASE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            run(&steps, case)?;
        }
    }
}

/// The Triage tab in the cache (NEX-424, rule 78).
mod triage {
    use super::*;
    use crate::triage::{
        Can, Lane, RepoRead, Said, TriageConfig, TriageFacts, TriageIssue, TriageRepo, Write,
    };
    use ngt_proto::{AuthorKind, IssueId, IssueState};

    const DAY: i64 = 86_400_000;
    const NOW: i64 = 100 * DAY;

    fn repo(id: u64, permission: &str) -> TriageRepo {
        TriageRepo {
            repo: RepoRecord {
                db_id: id,
                node_id: format!("R_{id}"),
                full_name: format!("org/repo{id}"),
                is_private: false,
            },
            permission: Some(permission.into()),
            has_issues: true,
            archived: false,
            creation_policy: Some("ALL".into()),
            labels: vec!["bug".into(), "needs-triage".into(), "needs-info".into()],
            labels_total: 3,
            issue_types: Some(vec!["Bug".into(), "Feature".into()]),
        }
    }

    /// Review of #611: the issue view's page names the repo's intake
    /// label as the Triage tab takes it: the config's, else the one found
    /// among the stored labels; a repo whose labels were not read has
    /// none (the journey then takes every known intake name).
    #[tokio::test]
    async fn an_issue_page_names_the_repos_intake_label() {
        let (_dir, cache) = super::issues::open("issue-page-intake");
        cache
            .record_triage_repos(vec![repo(7, "WRITE")], NOW)
            .await
            .unwrap();
        for repo in [7, 8] {
            cache
                .record_issue_detail(
                    NOW,
                    crate::issues::IssueDetailRecord {
                        issue: super::issues::issue(repo, 5, NOW),
                        comments_total: 0,
                        comments: vec![],
                        older: false,
                        timeline: crate::issues::Timeline::default(),
                        transferred_from: vec![],
                    },
                    None,
                )
                .await
                .unwrap();
        }
        let intake = |repo: u64, config: TriageConfig| {
            let cache = &cache;
            async move {
                cache
                    .issue_page(super::issues::id(repo, 5), config)
                    .await
                    .unwrap()
                    .unwrap()
                    .intake
            }
        };
        assert_eq!(
            intake(7, TriageConfig::default()).await.as_deref(),
            Some("needs-triage")
        );
        let mut own = TriageConfig::default();
        own.repo.insert(
            "Org/Repo7".into(),
            crate::triage::RepoRules {
                intake_label: Some("queue".into()),
                ..Default::default()
            },
        );
        assert_eq!(intake(7, own).await.as_deref(), Some("queue"));
        assert_eq!(intake(8, TriageConfig::default()).await, None);
    }

    fn open(repo: u64, number: u64, title: &str) -> TriageIssue {
        let mut i = super::issues::issue(repo, number, NOW - DAY);
        i.state = IssueState::Open;
        i.state_reason = None;
        i.closer = None;
        i.closed_at_ms = None;
        i.title = title.into();
        i.created_at_ms = NOW - 3 * DAY;
        TriageIssue {
            issue: i,
            facts: TriageFacts {
                said: vec![Said {
                    node_id: format!("C_{number}"),
                    login: Some("ci-bot".into()),
                    kind: AuthorKind::Bot,
                    association: "NONE".into(),
                    at_ms: NOW - 2 * DAY,
                    minimized: false,
                }],
                comments_total: 1,
                recent: vec![(format!("C_{number}"), "Template checked.".into())],
                acts: Vec::new(),
                acts_total: 0,
                suggestions: Some(Vec::new()),
                can: Can {
                    label: Some(true),
                    close: Some(true),
                    assign: Some(true),
                    kind: Some(true),
                },
                locked: false,
            },
        }
    }

    fn read(issues: Vec<TriageIssue>, complete: bool) -> RepoRead {
        RepoRead {
            total: issues.len() as u64,
            issues,
            complete,
        }
    }

    fn ask(repos: Vec<u64>) -> QueueAsk {
        QueueAsk {
            repos,
            unknown: 0,
            config: TriageConfig::default(),
            viewer: Some("me".into()),
            now_ms: NOW,
        }
    }

    fn numbers(q: &crate::triage::Queue, lane: Lane) -> Vec<u64> {
        q.lanes
            .iter()
            .find(|(l, _)| *l == lane)
            .map(|(_, r)| r.iter().map(|r| r.issue.record.number).collect())
            .unwrap_or_default()
    }

    /// A repo's read stores its issues, membership and facts in one
    /// transaction, and the queue judges them; a repo the viewer cannot
    /// triage shows no rows. A failed read keeps the rows and says why; an
    /// incomplete read prunes nothing; a complete one prunes what left.
    #[tokio::test]
    async fn a_repo_read_is_stored_and_judged() {
        let dir = Dir::new("triage-read");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_triage_repos(vec![repo(7, "WRITE"), repo(8, "READ")], NOW - 10)
            .await
            .unwrap();
        let r = cache
            .record_triage_read(
                7,
                NOW - 5,
                NOW - 4,
                read(
                    vec![
                        open(7, 1, "Tax ID missing on PDF"),
                        open(7, 2, "Dark mode labels"),
                    ],
                    true,
                ),
            )
            .await
            .unwrap();
        assert_eq!(r.inserted, 2);
        cache
            .record_triage_read(8, NOW - 5, NOW - 4, read(vec![open(8, 3, "x")], true))
            .await
            .unwrap();
        let q = cache.triage_queue(ask(vec![7, 8])).await.unwrap();
        assert_eq!(numbers(&q, Lane::New), [1, 2]);
        assert_eq!(q.triaged(), 1);
        assert_eq!(q.repos.len(), 2);
        let row = q.rows().next().unwrap();
        assert_eq!(row.facts.recent.len(), 1);
        assert_eq!(row.judged.last.map(|l| l.0), Some(crate::triage::Who::Bot));
        // A failed read: rows and facts stay, the error shows.
        let failed = Error::Host {
            host: "github.com".into(),
            message: "HTTP 502".into(),
        };
        cache
            .record_issue_tab_failure(
                crate::cache::triage_key(7),
                NOW - 2,
                &failed,
                Some(NOW + DAY),
            )
            .await
            .unwrap();
        let q = cache.triage_queue(ask(vec![7])).await.unwrap();
        assert_eq!(numbers(&q, Lane::New), [1, 2]);
        let sync = q.repos[0].sync.as_ref().unwrap();
        assert!(sync.last_error.is_some() && sync.last_synced_at_ms == Some(NOW - 5));
        // An incomplete read keeps #2; a complete one drops it.
        cache
            .record_triage_read(7, NOW - 1, NOW, read(vec![open(7, 1, "Tax ID")], false))
            .await
            .unwrap();
        assert_eq!(
            numbers(&cache.triage_queue(ask(vec![7])).await.unwrap(), Lane::New),
            [1, 2]
        );
        cache
            .record_triage_read(7, NOW, NOW, read(vec![open(7, 1, "Tax ID")], true))
            .await
            .unwrap();
        assert_eq!(
            numbers(&cache.triage_queue(ask(vec![7])).await.unwrap(), Lane::New),
            [1]
        );
        // An older read never replaces newer facts.
        let mut late = open(7, 1, "Tax ID");
        late.facts.said.clear();
        late.facts.recent.clear();
        late.facts.comments_total = 0;
        cache
            .record_triage_read(7, NOW - 100, NOW, read(vec![late], false))
            .await
            .unwrap();
        let q = cache.triage_queue(ask(vec![7])).await.unwrap();
        assert_eq!(q.rows().next().unwrap().facts.said.len(), 1);
    }

    /// A read that is not whole removes nothing by itself (review of
    /// #655): a row it did not return, newer than the oldest one it did or
    /// with the intake label, can be open (an update during the walk moved
    /// it past the cursor). It is not known until its state is read.
    #[tokio::test]
    async fn a_cut_read_removes_nothing_by_itself() {
        use crate::triage::Known;
        let dir = Dir::new("triage-cut");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_triage_repos(vec![repo(7, "WRITE")], NOW - 10)
            .await
            .unwrap();
        let at = |n: u64, updated: i64, label: Option<&str>| {
            let mut i = open(7, n, &format!("issue {n}"));
            i.issue.updated_at_ms = updated;
            if let Some(l) = label {
                i.issue.labels = vec![Label {
                    name: l.into(),
                    color: "ededed".into(),
                }];
                i.issue.labels_total = 1;
            }
            i
        };
        let first = vec![
            at(1, NOW - DAY, None),
            at(2, NOW - 2 * DAY, None),
            at(3, NOW - 9 * DAY, None),
            at(4, NOW - 9 * DAY, Some("Needs-Triage")),
        ];
        cache
            .record_triage_read(7, NOW - 5, NOW - 4, read(first, true))
            .await
            .unwrap();
        let cut = read(
            vec![at(1, NOW - DAY, None), at(5, NOW - 3 * DAY, None)],
            false,
        );
        let r = cache
            .record_triage_read(7, NOW - 3, NOW - 2, cut)
            .await
            .unwrap();
        assert_eq!(r.members_removed, 0);
        let q = cache.triage_queue(ask(vec![7])).await.unwrap();
        let mut known: Vec<(u64, bool)> = q
            .rows()
            .map(|r| (r.issue.record.number, r.known == Known::Current))
            .collect();
        known.sort_unstable();
        assert_eq!(
            known,
            [(1, true), (2, false), (3, false), (4, false), (5, true)]
        );
    }

    /// A closed or gone state, and a whole read that does not return an
    /// issue, hold everywhere the cache answers for the issue, not only in
    /// the queue (review of #655): its row, the issue page, the similar
    /// titles. A newer read of the issue ends it; an older one does not.
    #[tokio::test]
    async fn a_closed_state_holds_wherever_the_issue_shows() {
        use crate::cache::SaidNow;
        use crate::issues::Standing;
        use crate::triage::StateNow;
        let title = |n: u64| format!("Invoice sync fails with code {n}");
        let one = |n: u64| open(7, n, &title(n));
        let updated = one(1).issue.updated_at_ms;
        for (name, state, standing, words) in [
            (
                "closed",
                Some(StateNow::Closed {
                    updated_at_ms: updated + 5,
                }),
                Standing::Closed,
                "closed",
            ),
            (
                "gone",
                Some(StateNow::Gone),
                Standing::NotKnown,
                "open or closed not known",
            ),
            ("left", None, Standing::NotKnown, "open or closed not known"),
            ("not-read", None, Standing::Open, "open or closed not known"),
        ] {
            let dir = Dir::new(&format!("triage-state-{name}"));
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            cache
                .record_triage_repos(vec![repo(7, "WRITE")], NOW - 10)
                .await
                .unwrap();
            cache
                .record_triage_read(7, NOW - 9, NOW - 9, read(vec![one(1), one(2)], true))
                .await
                .unwrap();
            let standing_of = |n: u64| {
                let cache = cache.clone();
                async move {
                    let i = cache.issue(super::issues::id(7, n)).await.unwrap().unwrap();
                    (i.standing(), i.state_read, i.record)
                }
            };
            let similar = || {
                let cache = cache.clone();
                async move {
                    let found = cache
                        .similar_issues(super::issues::id(7, 2), title(2))
                        .await
                        .unwrap();
                    found[0].standing
                }
            };
            assert_eq!(standing_of(1).await.0, Standing::Open, "{name}");
            assert_eq!(similar().await, "open", "{name}");
            cache
                .record_triage_read(7, NOW - 5, NOW - 5, read(vec![one(2)], name == "left"))
                .await
                .unwrap();
            if let Some(state) = state {
                cache
                    .record_triage_states(
                        7,
                        NOW - 5,
                        NOW - 4,
                        vec![(super::issues::issue(7, 1, NOW).node_id, state)],
                    )
                    .await
                    .unwrap();
            }
            let (got, read_, record) = standing_of(1).await;
            assert_eq!(got, standing, "{name}");
            assert_eq!(similar().await, words, "{name}");
            let page = cache
                .issue_page(super::issues::id(7, 1), TriageConfig::default())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(page.issue.standing(), standing, "{name}");
            if name == "closed" {
                let s = read_.unwrap();
                assert_eq!((s.said, s.at_ms), (SaidNow::Closed, NOW - 4));
                assert_eq!(record.state, IssueState::Closed);
                // Why, when and by whom is not known, never "no reason".
                assert!(!record.state_reason_known);
                assert_eq!((record.closed_at_ms, record.closer), (None, None));
            }
            // An older read of the issue ends nothing; a newer one does.
            let detail = |updated: i64| {
                let mut issue = one(1).issue;
                issue.updated_at_ms = updated;
                crate::issues::IssueDetailRecord {
                    issue,
                    comments_total: 0,
                    comments: vec![],
                    older: false,
                    timeline: crate::issues::Timeline::default(),
                    transferred_from: vec![],
                }
            };
            cache
                .record_issue_detail(NOW - 8, detail(updated), None)
                .await
                .unwrap();
            assert_eq!(standing_of(1).await.0, standing, "{name}: an older read");
            cache
                .record_issue_detail(NOW - 1, detail(updated + 9), None)
                .await
                .unwrap();
            assert_eq!(standing_of(1).await.0, Standing::Open, "{name}: reopened");
            assert_eq!(similar().await, "open", "{name}: reopened");
        }
    }

    /// After the clock went back, a newer read of the issue ends a state
    /// read, by GitHub's time or on a tie; an older answer does not. A row
    /// seen before the step is not "seen" by a later read, and one that
    /// read returned is (review of #655).
    #[tokio::test]
    async fn a_clock_step_back_keeps_no_old_state() {
        use crate::issues::Standing;
        use crate::triage::{Known, StateNow};
        let title = |n: u64| format!("Invoice sync fails with code {n}");
        let one = |n: u64| open(7, n, &title(n));
        let updated = one(1).issue.updated_at_ms;
        let back = NOW - 10 * DAY;
        for (name, state, at) in [
            (
                "newer",
                StateNow::Closed {
                    updated_at_ms: updated + 5,
                },
                updated + 9,
            ),
            (
                "tie",
                StateNow::Closed {
                    updated_at_ms: updated + 5,
                },
                updated + 5,
            ),
            ("gone", StateNow::Gone, updated + 9),
            ("gone-tie", StateNow::Gone, updated),
        ] {
            let dir = Dir::new(&format!("triage-step-{name}"));
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            cache
                .record_triage_repos(vec![repo(7, "WRITE")], back)
                .await
                .unwrap();
            cache
                .record_triage_read(7, NOW - 9, NOW - 9, read(vec![one(1), one(2)], true))
                .await
                .unwrap();
            cache
                .record_triage_read(7, NOW - 5, NOW - 5, read(vec![one(2)], false))
                .await
                .unwrap();
            let node = super::issues::issue(7, 1, NOW).node_id;
            cache
                .record_triage_states(7, NOW - 5, NOW - 4, vec![(node, state)])
                .await
                .unwrap();
            let standing = || async {
                let i = cache.issue(super::issues::id(7, 1)).await.unwrap().unwrap();
                i.standing()
            };
            let closed = standing().await;
            assert_ne!(closed, Standing::Open, "{name}");
            let detail = |updated: i64| {
                let mut issue = one(1).issue;
                issue.updated_at_ms = updated;
                crate::issues::IssueDetailRecord {
                    issue,
                    comments_total: 0,
                    comments: vec![],
                    older: false,
                    timeline: crate::issues::Timeline::default(),
                    transferred_from: vec![],
                }
            };
            if name == "newer" {
                // Newer than the row, older than the state: it stays.
                cache
                    .record_issue_detail(back, detail(updated + 2), None)
                    .await
                    .unwrap();
                assert_eq!(standing().await, closed, "an older answer");
            }
            cache
                .record_issue_detail(back + 1, detail(at), None)
                .await
                .unwrap();
            assert_eq!(standing().await, Standing::Open, "{name}");
        }
        // Membership: #2 is returned by a read after the step, #1 not.
        let dir = Dir::new("triage-step-seen");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_triage_repos(vec![repo(7, "WRITE")], back)
            .await
            .unwrap();
        cache
            .record_triage_read(7, NOW, NOW, read(vec![one(1), one(2)], true))
            .await
            .unwrap();
        for at in [back, back + 5] {
            cache
                .record_triage_read(7, at, at, read(vec![one(2)], false))
                .await
                .unwrap();
            let q = cache.triage_queue(ask(vec![7])).await.unwrap();
            let mut known: Vec<(u64, Known, i64)> = q
                .rows()
                .map(|r| (r.issue.record.number, r.known, r.open_at_ms))
                .collect();
            known.sort_by_key(|(n, ..)| *n);
            assert_eq!(known[0].1, Known::NotRead, "not returned since the step");
            assert_eq!(known[1], (2, Known::Current, at), "returned at {at}");
        }
    }

    /// The facts are current only for the issue's newest update the cache
    /// holds (review of #655): a later read of the issue alone makes them
    /// old, for a row the read returned and for one its state read.
    #[tokio::test]
    async fn facts_of_an_older_update_are_not_current() {
        use crate::triage::{Known, StateNow};
        let dir = Dir::new("triage-facts-old");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_triage_repos(vec![repo(7, "WRITE")], NOW - 10)
            .await
            .unwrap();
        let all = || vec![open(7, 1, "a"), open(7, 2, "b"), open(7, 3, "c")];
        cache
            .record_triage_read(7, NOW - 9, NOW - 9, read(all(), true))
            .await
            .unwrap();
        let updated = open(7, 1, "a").issue.updated_at_ms;
        let newer = |n: u64| {
            let mut issue = open(7, n, "x").issue;
            issue.updated_at_ms = updated + 1;
            issue
        };
        let known = || async {
            let q = cache.triage_queue(ask(vec![7])).await.unwrap();
            let mut k: Vec<(u64, Known)> =
                q.rows().map(|r| (r.issue.record.number, r.known)).collect();
            k.sort_by_key(|(n, _)| *n);
            k.into_iter().map(|(_, k)| k).collect::<Vec<_>>()
        };
        assert_eq!(known().await, [Known::Current; 3]);
        // A detail read of #1, a tab read of #2: both after the facts.
        cache
            .record_issue_detail(
                NOW - 8,
                crate::issues::IssueDetailRecord {
                    issue: newer(1),
                    comments_total: 0,
                    comments: vec![],
                    older: false,
                    timeline: crate::issues::Timeline::default(),
                    transferred_from: vec![],
                },
                None,
            )
            .await
            .unwrap();
        let tab = crate::issues::TabFetch {
            tab_key: "is:issue".into(),
            started_ms: NOW - 8,
            finished_ms: NOW - 8,
            search: crate::issues::IssueSearch {
                issues: vec![newer(2)],
                complete: true,
                total: 1,
                hidden: None,
                read_all: true,
            },
        };
        cache.record_issue_tab(tab).await.unwrap();
        assert_eq!(
            known().await,
            [Known::Changed, Known::Changed, Known::Current]
        );
        // After a cut read: the host's state is of that newer update.
        cache
            .record_triage_read(7, NOW - 5, NOW - 5, read(vec![open(7, 3, "c")], false))
            .await
            .unwrap();
        let state = |n: u64| {
            (
                super::issues::issue(7, n, NOW).node_id,
                StateNow::Open {
                    updated_at_ms: updated + 1,
                },
            )
        };
        cache
            .record_triage_states(7, NOW - 5, NOW - 4, vec![state(1), state(2)])
            .await
            .unwrap();
        assert_eq!(
            known().await,
            [Known::Changed, Known::Changed, Known::Current]
        );
    }

    /// A decision a send claimed stays on screen when its issue leaves
    /// (review of #655): it is the only sign that a write may have gone
    /// out. After a state read and after a whole read, past the daily
    /// prune, and with the issue not in the cache it is counted. A staged
    /// one too.
    #[tokio::test]
    async fn a_decision_on_an_issue_that_left_stays_on_screen() {
        use crate::triage::{Known, StateNow};
        for whole in [false, true] {
            let dir = Dir::new(&format!("triage-left-{whole}"));
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            let id = |n| IssueId {
                host: Host::github_com(),
                repo_db_id: 7,
                number: n,
            };
            cache
                .record_triage_repos(vec![repo(7, "WRITE")], NOW - 10)
                .await
                .unwrap();
            let all = vec![open(7, 1, "a"), open(7, 2, "b"), open(7, 3, "c")];
            cache
                .record_triage_read(7, NOW - 9, NOW - 9, read(all, true))
                .await
                .unwrap();
            for n in [1, 2] {
                cache
                    .stage_triage(id(n), "t".into(), vec![Write::Lock], NOW)
                    .await
                    .unwrap();
            }
            let one = cache.triage_staged().await.unwrap()[0].clone();
            assert!(cache.claim_triage(id(1), one.seq, NOW).await.unwrap());
            cache
                .record_triage_read(7, NOW - 5, NOW - 5, read(vec![open(7, 3, "c")], whole))
                .await
                .unwrap();
            if !whole {
                let states = [1, 2]
                    .map(|n| {
                        let node = super::issues::issue(7, n, NOW).node_id;
                        (node, StateNow::Closed { updated_at_ms: NOW })
                    })
                    .to_vec();
                cache
                    .record_triage_states(7, NOW - 5, NOW - 4, states)
                    .await
                    .unwrap();
            }
            let shown = || async {
                let q = cache.triage_queue(ask(vec![7])).await.unwrap();
                let known: Vec<Known> = q
                    .rows()
                    .filter(|r| r.staged.is_some())
                    .map(|r| r.known)
                    .collect();
                (
                    numbers(&q, Lane::Sending),
                    numbers(&q, Lane::Staged),
                    known,
                    q.decisions_not_shown,
                )
            };
            let want = (vec![1], vec![2], vec![Known::Left; 2], 0);
            assert_eq!(shown().await, want, "whole {whole}");
            cache.prune(NOW + 40 * DAY, vec![]).await.unwrap();
            assert_eq!(shown().await, want, "whole {whole}: past the prune");
            // No state read asks for them again.
            assert!(cache.triage_unseen(ask(vec![7])).await.unwrap().is_empty());
            // The issue is not in the cache (a rebuild): counted.
            cache
                .call(|c| {
                    c.execute("DELETE FROM issues WHERE number = 1", [])
                        .map_err(|e| Error::cache("drop an issue", e))
                })
                .await
                .unwrap();
            assert_eq!(shown().await, (vec![], vec![2], vec![Known::Left], 1));
        }
    }

    /// A state is stored only for the read it followed, and only for a row
    /// that read did not return (#645): a later read, another repo's
    /// issue and a returned row keep what is stored.
    #[tokio::test]
    async fn a_state_changes_only_the_rows_its_read_did_not_return() {
        use crate::triage::{Known, StateNow};
        let dir = Dir::new("triage-states");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_triage_repos(vec![repo(7, "WRITE"), repo(8, "WRITE")], NOW - 10)
            .await
            .unwrap();
        let two = || vec![open(7, 1, "one"), open(7, 2, "two")];
        cache
            .record_triage_read(7, NOW - 9, NOW - 9, read(two(), true))
            .await
            .unwrap();
        cache
            .record_triage_read(8, NOW - 9, NOW - 9, read(vec![open(8, 3, "x")], true))
            .await
            .unwrap();
        cache
            .record_triage_read(7, NOW - 5, NOW - 5, read(vec![open(7, 1, "one")], false))
            .await
            .unwrap();
        let node = |repo: u64, n: u64| super::issues::issue(repo, n, NOW).node_id;
        let closed = |id: String| vec![(id, StateNow::Closed { updated_at_ms: NOW })];
        let shown = || async {
            let q = cache.triage_queue(ask(vec![7, 8])).await.unwrap();
            let mut n: Vec<(u64, Known)> =
                q.rows().map(|r| (r.issue.record.number, r.known)).collect();
            n.sort_by_key(|(n, _)| *n);
            n
        };
        let before = [
            (1, Known::Current),
            (2, Known::NotRead),
            (3, Known::Current),
        ];
        assert_eq!(shown().await, before);
        for (began, id) in [
            (NOW - 9, node(7, 2)), // an older read's state
            (NOW - 1, node(7, 2)), // a read that is not stored
            (NOW - 5, node(7, 1)), // the read returned it
            (NOW - 5, node(8, 3)), // another repo's
            (NOW - 5, "I_other".into()),
        ] {
            let left = cache
                .record_triage_states(7, began, began, closed(id))
                .await
                .unwrap();
            assert_eq!(left, 0);
        }
        assert_eq!(shown().await, before);
        // Open and unchanged; then the facts' update is older than GitHub's.
        let updated = open(7, 2, "two").issue.updated_at_ms;
        for (at, known) in [(updated, Known::Current), (updated + 1, Known::Changed)] {
            let now = vec![(node(7, 2), StateNow::Open { updated_at_ms: at })];
            cache
                .record_triage_states(7, NOW - 5, NOW - 5, now)
                .await
                .unwrap();
            assert_eq!(shown().await[1], (2, known));
        }
        // A read of the issue alone makes its row newer, not its facts.
        let mut newer = super::issues::issue(7, 2, updated + 1);
        newer.state = IssueState::Open;
        (newer.state_reason, newer.closer, newer.closed_at_ms) = (None, None, None);
        let detail = crate::issues::IssueDetailRecord {
            issue: newer,
            comments_total: 0,
            comments: vec![],
            older: false,
            timeline: crate::issues::Timeline::default(),
            transferred_from: vec![],
        };
        cache
            .record_issue_detail(NOW - 4, detail, None)
            .await
            .unwrap();
        assert_eq!(shown().await[1], (2, Known::Changed));
        let left = cache
            .record_triage_states(7, NOW - 5, NOW - 5, closed(node(7, 2)))
            .await
            .unwrap();
        assert_eq!(left, 1);
        assert_eq!(shown().await.len(), 2);
    }

    /// Issue #645: a repo with more labels than read and no known one
    /// among them has no known intake label: an issue that carries a known
    /// name still waits by rule 4, and no repo is said to have none.
    #[tokio::test]
    async fn a_cut_label_list_never_says_no_intake_label() {
        let dir = Dir::new("triage-labels-cut");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let mut cut = repo(7, "WRITE");
        cut.labels = vec!["bug".into()];
        cut.labels_total = 120;
        let mut whole = repo(8, "WRITE");
        whole.labels = vec!["bug".into()];
        whole.labels_total = 1;
        cache
            .record_triage_repos(vec![cut, whole], NOW - 10)
            .await
            .unwrap();
        for id in [7, 8] {
            let mut i = open(id, id, "an issue");
            // A member answered: only the label keeps it in the queue.
            i.facts.said[0].association = "MEMBER".into();
            i.facts.said[0].kind = AuthorKind::User;
            i.issue.labels = vec![Label {
                name: "Needs-Triage".into(),
                color: "ededed".into(),
            }];
            i.issue.labels_total = 1;
            cache
                .record_triage_read(id, NOW - 5, NOW - 5, read(vec![i], true))
                .await
                .unwrap();
        }
        let q = cache.triage_queue(ask(vec![7, 8])).await.unwrap();
        let of = |id: u64| q.repos.iter().find(|r| r.repo_db_id == id).unwrap();
        assert_eq!(
            (of(7).intake.as_deref(), of(7).intake_unknown),
            (None, true)
        );
        assert_eq!(
            (of(8).intake.as_deref(), of(8).intake_unknown),
            (None, false)
        );
        assert!(of(7).needs_info_unknown && !of(8).needs_info_unknown);
        assert_eq!(numbers(&q, Lane::New), [7]);
    }

    /// Issue #645: a read that could not see the parent or the duplicate
    /// keeps the stored ones while the issue's update is the same; after a
    /// newer update they are not known. A read that says "none" replaces
    /// them.
    #[tokio::test]
    async fn a_denied_parent_keeps_the_stored_one() {
        use crate::issues::IssueLink;
        let dir = Dir::new("issue-parent-denied");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let link = IssueLink {
            repo_db_id: 7,
            full_name: "org/repo7".into(),
            number: 9,
        };
        let known = Some(Some(link));
        let mut started = NOW;
        let mut store = |parent: Option<Option<IssueLink>>, updated: i64| {
            let mut i = open(7, 1, "a").issue;
            i.updated_at_ms = updated;
            (i.parent, i.duplicate_of) = (parent.clone(), parent);
            started += 1;
            let (cache, at) = (cache.clone(), started);
            async move {
                let fetch = crate::issues::TabFetch {
                    tab_key: "t".into(),
                    started_ms: at,
                    finished_ms: at,
                    search: crate::issues::IssueSearch {
                        issues: vec![i.clone()],
                        complete: true,
                        total: 1,
                        hidden: None,
                        read_all: true,
                    },
                };
                cache.record_issue_tab(fetch).await.unwrap();
                let r = cache
                    .issue(super::issues::id(7, 1))
                    .await
                    .unwrap()
                    .unwrap()
                    .record;
                (r.parent, r.duplicate_of)
            }
        };
        let both = |v: Option<Option<IssueLink>>| (v.clone(), v);
        assert_eq!(store(known.clone(), NOW).await, both(known.clone()));
        assert_eq!(store(None, NOW).await, both(known.clone()), "kept");
        assert_eq!(store(Some(None), NOW).await, both(Some(None)), "none");
        assert_eq!(store(known.clone(), NOW).await, both(known));
        assert_eq!(store(None, NOW + 1).await, both(None), "not known");
    }

    /// #645: the issues of a tab that is not configured any more leave it,
    /// and the next prune past the retention deletes them with their text.
    /// `:next`'s searches, the Triage tab and its repos stay. Nothing goes
    /// with no tab to keep.
    #[tokio::test]
    async fn a_removed_issue_tab_is_forgotten_and_pruned() {
        use crate::issues::Tab;
        let (_dir, cache) = super::issues::open("issue-tabs-forget");
        let tab = |key: &str, n: u64| {
            let mut i = open(7, n, "a title").issue;
            i.body = Some("private words".into());
            crate::issues::TabFetch {
                tab_key: key.into(),
                started_ms: NOW,
                finished_ms: NOW,
                search: crate::issues::IssueSearch {
                    issues: vec![i],
                    complete: true,
                    total: 1,
                    hidden: None,
                    read_all: true,
                },
            }
        };
        let mine = Tab::new("Mine", "is:issue author:@me repo:o/kept").unwrap();
        let next: Vec<String> = crate::next::IssueSource::ALL
            .iter()
            .map(|s| s.tab().key)
            .collect();
        let gone = "is:issue label:removed";
        for (n, key) in [gone, &mine.key, &next[0], &next[1], crate::triage::TAB_KEY]
            .into_iter()
            .enumerate()
        {
            cache
                .record_issue_tab(tab(key, n as u64 + 1))
                .await
                .unwrap();
        }
        cache
            .record_triage_read(7, NOW, NOW, read(vec![open(7, 9, "x")], true))
            .await
            .unwrap();
        let members = |key: &str| {
            let (cache, key) = (cache.clone(), key.to_owned());
            async move {
                let view = cache.issue_tab(key, 10).await.unwrap();
                (view.issues.len(), view.sync.is_some())
            }
        };
        cache.prune(NOW, vec![]).await.unwrap();
        assert_eq!(members(gone).await, (1, true), "no tab known: nothing goes");
        // The daily prune, beside the sections; a clone of the handle has
        // the same tabs. Not before it is due.
        let keep = Tab::kept(std::slice::from_ref(&mine));
        cache.clone().keep_issue_tabs(keep);
        assert_eq!(members(gone).await, (1, true), "only the prune forgets");
        assert!(cache.prune_if_due(NOW, vec![]).await.unwrap().is_some());
        assert_eq!(members(gone).await, (0, false));
        for key in [&mine.key, &next[0], &next[1], crate::triage::TAB_KEY] {
            assert_eq!(members(key).await, (1, true), "{key}");
        }
        assert_eq!(
            members(&crate::cache::triage_key(7)).await,
            (1, true),
            "a triage repo's rows are its own sync's to forget"
        );
        // The issue stays 30 days, then goes with its text.
        let id = |n| super::issues::id(7, n);
        cache.prune(NOW, vec![]).await.unwrap();
        assert!(cache.issue(id(1)).await.unwrap().is_some());
        cache.prune(NOW + 31 * DAY, vec![]).await.unwrap();
        assert!(cache.issue(id(1)).await.unwrap().is_none());
        assert!(cache.issue(id(2)).await.unwrap().is_some());
        let words: i64 = cache
            .call(|c| {
                c.query_row("SELECT count(*) FROM issue_bodies", [], |r| r.get(0))
                    .map_err(|e| Error::cache("count bodies", e))
            })
            .await
            .unwrap();
        assert_eq!(words, 5, "the text of #1 went with it");
    }

    /// Rows no read reached for 30 days of syncs leave when the sync says so
    /// (review of #655): else the rows that wait on nobody in a repo that
    /// is never whole would grow without bound. One a state read found
    /// open, and one with a decision, stay; a repo not synced loses none.
    /// The daily prune removes none (review of #679).
    #[tokio::test]
    async fn rows_no_read_reaches_for_long_are_forgotten() {
        use crate::triage::StateNow;
        let dir = Dir::new("triage-unseen-long");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_triage_repos(vec![repo(7, "WRITE")], NOW)
            .await
            .unwrap();
        let all = (1..=4).map(|n| open(7, n, "x")).collect();
        cache
            .record_triage_read(7, NOW, NOW, read(all, true))
            .await
            .unwrap();
        let id = IssueId {
            host: Host::github_com(),
            repo_db_id: 7,
            number: 4,
        };
        cache
            .stage_triage(id, "t".into(), vec![Write::Lock], NOW)
            .await
            .unwrap();
        let members = || async {
            let key = crate::cache::triage_key(7);
            let mut n: Vec<u64> = cache
                .issue_tab(key, 10)
                .await
                .unwrap()
                .issues
                .iter()
                .map(|i| i.record.number)
                .collect();
            n.sort_unstable();
            n
        };
        cache.forget_unseen_triage(7).await.unwrap();
        assert_eq!(members().await, [1, 2, 3, 4], "not synced since");
        for (day, left) in [(30, vec![1, 2, 3, 4]), (31, vec![1, 3, 4])] {
            let at = NOW + day * DAY;
            cache
                .record_triage_read(7, at, at, read(vec![open(7, 3, "x")], false))
                .await
                .unwrap();
            let one = super::issues::issue(7, 1, NOW).node_id;
            let updated_at_ms = open(7, 1, "x").issue.updated_at_ms;
            cache
                .record_triage_states(7, at, at, vec![(one, StateNow::Open { updated_at_ms })])
                .await
                .unwrap();
            cache.prune(at, vec![]).await.unwrap();
            assert_eq!(members().await, [1, 2, 3, 4], "day {day}: the prune");
            cache.forget_unseen_triage(8).await.unwrap();
            assert_eq!(members().await, [1, 2, 3, 4], "another repo's");
            cache.forget_unseen_triage(7).await.unwrap();
            assert_eq!(members().await, left, "day {day}");
        }
    }

    /// #645: a lost repo is marked, and its rows go when the mark and its
    /// last good read are both older than the retention (review of #679).
    /// 7 is not 77; a decision stays, on screen.
    #[tokio::test]
    async fn a_lost_triage_repo_is_forgotten_after_the_retention() {
        let dir = Dir::new("triage-forget");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let repos = [7u64, 8, 77];
        cache
            .record_triage_repos(repos.map(|r| repo(r, "WRITE")).to_vec(), NOW)
            .await
            .unwrap();
        for r in repos {
            cache
                .record_triage_read(r, NOW, NOW, read(vec![open(r, 1, "x")], true))
                .await
                .unwrap();
        }
        let id = IssueId {
            host: Host::github_com(),
            repo_db_id: 7,
            number: 1,
        };
        cache
            .stage_triage(id, "t".into(), vec![Write::Lock], NOW)
            .await
            .unwrap();
        let left = || async {
            let mut rows = Vec::new();
            for r in repos {
                let tab = cache.issue_tab(crate::cache::triage_key(r), 10).await;
                if !tab.unwrap().issues.is_empty() {
                    rows.push(r);
                }
            }
            rows
        };
        let lost = || Looked {
            lost: vec![7],
            triaged: vec![77],
            ..Looked::default()
        };
        // The last good read is old, the mark is new; then the other way.
        let day = |n: i64| NOW + n * DAY;
        cache.forget_triage_repos(day(40), lost()).await.unwrap();
        assert_eq!(left().await, [7, 8, 77], "marked on day 40");
        cache
            .record_triage_read(7, day(50), day(50), read(vec![open(7, 1, "x")], true))
            .await
            .unwrap();
        cache.forget_triage_repos(day(75), lost()).await.unwrap();
        assert_eq!(left().await, [7, 8, 77], "read on day 50");
        let n = cache.forget_triage_repos(day(81), lost()).await.unwrap();
        assert_eq!((n, left().await), (1, vec![8, 77]));
        assert_eq!(cache.triage_staged().await.unwrap().len(), 1);
        let q = cache.triage_queue(ask(vec![8])).await.unwrap();
        assert_eq!(numbers(&q, Lane::Staged), [1], "and stays on screen");
        // A mark from a clock that was ahead counts from now: not longer
        // than the retention, and not shorter. 77 is lost; 7 is another.
        let other = || Looked {
            lost: vec![77],
            ..Looked::default()
        };
        for (at, kept) in [(300, true), (100, true), (129, true), (131, false)] {
            cache.forget_triage_repos(day(at), other()).await.unwrap();
            let want = if kept { vec![8, 77] } else { vec![8] };
            assert_eq!(left().await, want, "day {at}");
        }
    }

    /// Review of #679: a repo that GitHub did not find says so until a sync
    /// finds it; a repo with nothing to forget gets no mark, and its facts
    /// leave by their own age when it is not looked at.
    #[tokio::test]
    async fn a_repo_not_found_is_marked_and_one_without_rows_is_not() {
        let dir = Dir::new("triage-not-found");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_triage_repos(vec![repo(7, "WRITE"), repo(8, "READ")], NOW)
            .await
            .unwrap();
        cache
            .record_triage_read(7, NOW, NOW, read(vec![open(7, 1, "x")], true))
            .await
            .unwrap();
        let marks = || {
            let conn = Connection::open(cache.path()).unwrap();
            let mut s = conn
                .prepare("SELECT key FROM meta WHERE key GLOB 'triage_*' ORDER BY key")
                .unwrap();
            let keys = s.query_map([], |r| r.get::<_, String>(0)).unwrap();
            keys.collect::<rusqlite::Result<Vec<_>>>().unwrap()
        };
        let state = |id: u64| {
            let cache = cache.clone();
            async move {
                let mut q = cache.triage_queue(ask(vec![id])).await.unwrap();
                let r = q.repos.remove(0);
                (r.gone, r.permission.is_some())
            }
        };
        let gone = |ids: &[u64]| Looked {
            gone: ids.to_vec(),
            ..Looked::default()
        };
        cache.forget_triage_repos(NOW, gone(&[7, 8])).await.unwrap();
        assert_eq!(
            marks(),
            ["triage_gone:7", "triage_gone:8", "triage_lost:7"],
            "8 has nothing to forget later"
        );
        assert_eq!(
            (state(7).await, state(8).await),
            ((true, false), (true, false))
        );
        // Found again.
        cache
            .record_triage_repos(vec![repo(7, "WRITE")], NOW + 1)
            .await
            .unwrap();
        let found = Looked {
            gone: vec![8],
            triaged: vec![7],
            ..Looked::default()
        };
        cache.forget_triage_repos(NOW + 1, found).await.unwrap();
        assert_eq!(marks(), ["triage_gone:8"]);
        assert_eq!(
            (state(7).await, state(8).await),
            ((false, true), (true, false))
        );
        // Not looked at, with facts only.
        cache
            .record_triage_repos(vec![repo(8, "READ")], NOW)
            .await
            .unwrap();
        for (day, kept) in [(30, true), (31, false)] {
            let other = Looked {
                triaged: vec![7],
                all: Some(vec![7]),
                ..Looked::default()
            };
            cache
                .forget_triage_repos(NOW + day * DAY, other)
                .await
                .unwrap();
            assert_eq!(state(8).await, (false, kept), "day {day}");
            assert!(marks().is_empty());
        }
    }

    /// Review of #679: an issue of another host names a repo. The words go
    /// to the screen, never to the log.
    #[tokio::test]
    async fn an_issue_of_another_host_stays_out_of_the_log() {
        let dir = Dir::new("locate-log");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        for target in [
            "https://ghe.acme.test/acme-leak/secret/issues/1",
            "issue:gh@ghe.acme-leak.test:7:1",
        ] {
            let target = crate::grammar::IssueTarget::parse(target).unwrap();
            let e = crate::issue_writes::locate(&cache, &target)
                .await
                .unwrap_err();
            assert_eq!(e.code(), crate::ErrorCode::Usage);
            assert!(e.to_string().contains("acme-leak"), "{e}");
            assert!(!e.log_text().contains("acme-leak"), "{}", e.log_text());
        }
    }

    /// A send claims a decision before its first write (review of #610):
    /// only one claim of a decision holds. A send that stopped between a
    /// write and its end (a crash, a quit) leaves the claim: after a
    /// restart the row shows as "may have gone out", is not staged, and
    /// no batch takes it; only a new decision or a drop ends it. A send
    /// that ended gives the claim back: staged again when nothing went
    /// out, gone when something did.
    #[tokio::test]
    async fn a_claimed_decision_is_never_sent_again_by_itself() {
        let dir = Dir::new("triage-claim");
        let id = |n| IssueId {
            host: Host::github_com(),
            repo_db_id: 7,
            number: n,
        };
        let staged_at = |c: &Cache, n: u64| {
            let c = c.clone();
            async move {
                c.triage_staged()
                    .await
                    .unwrap()
                    .into_iter()
                    .find(|s| s.issue.number == n)
            }
        };
        {
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            cache
                .record_triage_repos(vec![repo(7, "TRIAGE")], NOW)
                .await
                .unwrap();
            cache
                .record_triage_read(
                    7,
                    NOW,
                    NOW,
                    read(
                        vec![open(7, 1, "a"), open(7, 2, "b"), open(7, 3, "c")],
                        true,
                    ),
                )
                .await
                .unwrap();
            for n in [1, 2, 3] {
                cache
                    .stage_triage(id(n), "t".into(), vec![Write::Lock], NOW + n as i64)
                    .await
                    .unwrap();
            }
            let one = staged_at(&cache, 1).await.unwrap();
            // A plan of another decision (its time differs) claims nothing.
            assert!(!cache.claim_triage(id(1), one.seq, NOW).await.unwrap());
            assert!(
                cache
                    .claim_triage(id(1), one.seq, one.decided_at_ms)
                    .await
                    .unwrap()
            );
            // A second send (another ngt on this cache) gets nothing.
            let other = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            assert!(
                !other
                    .claim_triage(id(1), one.seq, one.decided_at_ms)
                    .await
                    .unwrap()
            );
            drop(other);
            // #2: nothing went out: staged again. #3: a write went out.
            let two = staged_at(&cache, 2).await.unwrap();
            assert!(
                cache
                    .claim_triage(id(2), two.seq, two.decided_at_ms)
                    .await
                    .unwrap()
            );
            cache.release_triage(id(2), two.seq, false).await.unwrap();
            assert_eq!(staged_at(&cache, 2).await, Some(two));
            let three = staged_at(&cache, 3).await.unwrap();
            assert!(
                cache
                    .claim_triage(id(3), three.seq, three.decided_at_ms)
                    .await
                    .unwrap()
            );
            cache.release_triage(id(3), three.seq, true).await.unwrap();
            // ngt stops here: #1's claim is never given back.
        }
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let staged: Vec<u64> = cache
            .triage_staged()
            .await
            .unwrap()
            .iter()
            .map(|s| s.issue.number)
            .collect();
        assert_eq!(staged, [2], "no batch takes #1 again");
        let q = cache.triage_queue(ask(vec![7])).await.unwrap();
        assert_eq!(numbers(&q, Lane::Staged), [2]);
        assert_eq!(numbers(&q, Lane::Sending), [1], "may have gone out");
        assert_eq!(numbers(&q, Lane::New), [3], "sent: it waits as GitHub says");
        assert_eq!(q.staged(), 1);
        let row = q.rows().find(|r| r.issue.id == id(1)).unwrap();
        let left = row.staged.clone().unwrap();
        assert!(left.sending);
        assert!(
            !cache
                .claim_triage(id(1), left.seq, left.decided_at_ms)
                .await
                .unwrap()
        );
        // Only the user's choice ends it: a drop, or a new decision. An
        // undo of the drop never stages it again: `w` would send it a
        // second time (review of #610).
        cache
            .unstage_triage(id(1), Some(left.clone()))
            .await
            .unwrap();
        assert_eq!(staged_at(&cache, 1).await, None, "never staged again");
        cache.unstage_triage(id(1), None).await.unwrap();
        let q = cache.triage_queue(ask(vec![7])).await.unwrap();
        assert!(numbers(&q, Lane::Sending).is_empty());
        let two = staged_at(&cache, 2).await.unwrap();
        assert!(
            cache
                .claim_triage(id(2), two.seq, two.decided_at_ms)
                .await
                .unwrap()
        );
        cache
            .stage_triage(id(2), "t".into(), vec![Write::Unlock], NOW + 9)
            .await
            .unwrap();
        // The send of the old decision ends with nothing sent: the new
        // decision stays, the old one goes.
        cache.release_triage(id(2), two.seq, false).await.unwrap();
        let q = cache.triage_queue(ask(vec![7])).await.unwrap();
        assert!(numbers(&q, Lane::Sending).is_empty());
        assert_eq!(staged_at(&cache, 2).await.unwrap().writes, [Write::Unlock]);
    }

    /// Decisions are kept in the cache: a staged decision moves its row
    /// to STAGED and survives a reopen; a second decision replaces it and
    /// undo restores the first in its place; a snooze hides the row.
    #[tokio::test]
    async fn decisions_and_snoozes_survive_a_restart() {
        let dir = Dir::new("triage-staged");
        let id = |n| IssueId {
            host: Host::github_com(),
            repo_db_id: 7,
            number: n,
        };
        {
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            cache
                .record_triage_repos(vec![repo(7, "TRIAGE")], NOW)
                .await
                .unwrap();
            cache
                .record_triage_read(
                    7,
                    NOW,
                    NOW,
                    read(
                        vec![open(7, 1, "a"), open(7, 2, "b"), open(7, 3, "c")],
                        true,
                    ),
                )
                .await
                .unwrap();
            let before = cache
                .stage_triage(id(2), "t".into(), vec![Write::Lock], NOW)
                .await
                .unwrap();
            assert!(before.is_none());
            let first = cache
                .stage_triage(id(1), "t".into(), vec![Write::Reopen], NOW)
                .await
                .unwrap();
            assert!(first.is_none());
            let replaced = cache
                .stage_triage(
                    id(1),
                    "t".into(),
                    vec![Write::Comment {
                        body: "hi".into(),
                        asks_info: false,
                    }],
                    NOW,
                )
                .await
                .unwrap()
                .unwrap();
            assert_eq!(replaced.writes, [Write::Reopen]);
            cache.unstage_triage(id(1), Some(replaced)).await.unwrap();
            cache
                .snooze_triage(id(3), Some((NOW + DAY, "open|-|0".into())), NOW)
                .await
                .unwrap();
        }
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let q = cache.triage_queue(ask(vec![7])).await.unwrap();
        assert_eq!(numbers(&q, Lane::Staged), [2, 1], "in the order decided");
        let staged: Vec<_> = q.rows().filter_map(|r| r.staged.as_ref()).collect();
        assert_eq!(staged[1].writes, [Write::Reopen], "undo restored it");
        assert_eq!(q.snoozed.len(), 1);
        assert!(numbers(&q, Lane::New).is_empty());
        cache.unstage_triage(id(2), None).await.unwrap();
        cache.snooze_triage(id(3), None, NOW).await.unwrap();
        let q = cache.triage_queue(ask(vec![7])).await.unwrap();
        assert_eq!(numbers(&q, Lane::New), [2, 3]);
        assert_eq!(cache.triage_staged().await.unwrap().len(), 1);
    }

    /// A stored issue with a similar title is a hint; a title that shares
    /// one word is not; another repo's issue never is.
    #[tokio::test]
    async fn similar_titles_are_hints() {
        let dir = Dir::new("triage-similar");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_triage_repos(vec![repo(7, "ADMIN"), repo(8, "ADMIN")], NOW)
            .await
            .unwrap();
        cache
            .record_triage_read(
                7,
                NOW,
                NOW,
                read(
                    vec![
                        open(7, 1, "Invoice sync fails on a 502"),
                        open(7, 2, "Invoice export is slow"),
                        open(7, 3, "Invoice sync breaks after 502 from billing"),
                    ],
                    true,
                ),
            )
            .await
            .unwrap();
        cache
            .record_triage_read(
                8,
                NOW,
                NOW,
                read(vec![open(8, 9, "Invoice sync 502")], true),
            )
            .await
            .unwrap();
        let id = IssueId {
            host: Host::github_com(),
            repo_db_id: 7,
            number: 3,
        };
        let found = cache
            .similar_issues(id, "Invoice sync breaks after 502 from billing".into())
            .await
            .unwrap();
        let numbers: Vec<u64> = found.iter().map(|s| s.number).collect();
        assert_eq!(numbers, [1]);
    }

    /// The schema refuses facts that do not add up: fewer comments than
    /// read, a non-array, more texts than comments.
    #[test]
    fn the_schema_refuses_facts_that_do_not_add_up() {
        let dir = Dir::new("triage-schema");
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let path = cache.path().to_owned();
        drop(cache);
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
               VALUES (7, 'R_7', 'o/r', 0, 1);
             INSERT INTO issues (pk, repo_db_id, number, node_id, title, state, state_reason_known,
               type_known, author_association, labels_json, labels_total, assignees_json,
               assignees_total, created_at_ms, updated_at_ms, host_updated_at, fetched_at_ms)
               VALUES (1, 7, 1, 'I_1', 't', 'open', 1, 1, 'NONE', '[]', 0, '[]', 0, 1, 1, 'x', 1);",
        )
        .unwrap();
        for bad in [
            "INSERT INTO issue_triage_facts VALUES (1, 1, '[{},{}]', 1, '[]', '[]', 0, NULL, '{}', 0, 1)",
            "INSERT INTO issue_triage_facts VALUES (1, 1, '{}', 0, '[]', '[]', 0, NULL, '{}', 0, 1)",
            "INSERT INTO issue_triage_facts VALUES (1, 1, '[]', 0, '[[1,2]]', '[]', 0, NULL, '{}', 0, 1)",
            "INSERT INTO issue_triage_facts VALUES (1, 1, '[]', 0, '[]', '[]', 0, '{}', '{}', 0, 1)",
            "INSERT INTO issue_triage_facts VALUES (1, 1, '[]', 0, '[]', '[]', 0, NULL, '{}', 0, 0)",
            "INSERT INTO triage_repos VALUES (7, 1, '', 1, 0, NULL, '[]', 0, NULL)",
            "INSERT INTO triage_repos VALUES (7, 1, 'READ', 1, 0, NULL, '[\"a\"]', 0, NULL)",
            "INSERT INTO issue_triage_asked VALUES ('pr:gh:7:1', 1)",
        ] {
            assert!(conn.execute_batch(bad).is_err(), "{bad}");
        }
        conn.execute_batch(
            "INSERT INTO issue_triage_facts VALUES (1, 1, '[]', 0, '[]', '[]', 0, NULL, '{}', 0, 1)",
        )
        .unwrap();
    }

    /// Step 87 upgrades a cache in place (#645): the rows and their facts
    /// stay. Facts take the update of the read that stored their row; the
    /// facts of a row that was read again since have none, and are not
    /// current until the next read (review of #655).
    #[tokio::test]
    async fn step_87_upgrades_in_place() {
        use crate::triage::Known;
        let dir = Dir::new("triage-upgrade-87");
        let path = {
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            cache
                .record_triage_repos(vec![repo(7, "WRITE")], NOW)
                .await
                .unwrap();
            let two = vec![open(7, 1, "a"), open(7, 2, "b")];
            cache
                .record_triage_read(7, NOW, NOW, read(two, true))
                .await
                .unwrap();
            let detail = crate::issues::IssueDetailRecord {
                issue: open(7, 2, "b").issue,
                comments_total: 0,
                comments: vec![],
                older: false,
                timeline: crate::issues::Timeline::default(),
                transferred_from: vec![],
            };
            cache
                .record_issue_detail(NOW + 5, detail, None)
                .await
                .unwrap();
            cache.path().to_owned()
        };
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(UNDO_87).unwrap();
        conn.execute_batch("PRAGMA user_version = 86;").unwrap();
        drop(conn);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let q = cache.triage_queue(ask(vec![7])).await.unwrap();
        let mut known: Vec<(u64, Known)> =
            q.rows().map(|r| (r.issue.record.number, r.known)).collect();
        known.sort_by_key(|(n, _)| *n);
        assert_eq!(known, [(1, Known::Current), (2, Known::Changed)]);
        drop(cache);
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        for bad in [
            "INSERT INTO issue_state_reads VALUES (2, 0, 1, 'open', 1)",
            "INSERT INTO issue_state_reads VALUES (2, 1, 1, 'open', NULL)",
            "INSERT INTO issue_state_reads VALUES (2, 1, 1, 'gone', 1)",
            "INSERT INTO issue_state_reads VALUES (2, 1, 1, 'shut', NULL)",
        ] {
            assert!(conn.execute_batch(bad).is_err(), "{bad}");
        }
    }

    /// Step 78 upgrades a cache in place: the rows stay, the tables come.
    #[tokio::test]
    async fn step_78_upgrades_in_place() {
        let dir = Dir::new("triage-upgrade");
        let path = {
            let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
            cache
                .record_section_fetch(fetch("s", 100, true, vec![pr(1, 1, "a", 10)]))
                .await
                .unwrap();
            cache.path().to_owned()
        };
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(UNDO_78).unwrap();
        conn.execute_batch("PRAGMA user_version = 77;").unwrap();
        drop(conn);
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        cache
            .record_triage_repos(vec![repo(7, "WRITE")], NOW)
            .await
            .unwrap();
        let q = cache.triage_queue(ask(vec![7])).await.unwrap();
        assert_eq!(q.triaged(), 1, "{:?}", q.repos);
        drop(cache);
        wait_until_closed(&path);
        let conn = Connection::open(&path).unwrap();
        let prs: i64 = conn
            .query_row("SELECT count(*) FROM pull_requests", [], |r| r.get(0))
            .unwrap();
        assert_eq!(prs, 1, "the rows stay");
    }
}
