//! Writes. Every public function is one transaction: readers never see half
//! an update, and a failed write changes nothing.
//!
//! Data rules (AGENTS.md, "Correctness and data accuracy"; NEX-25):
//! - Every row a fetch writes is stamped with the fetch's start time, never
//!   the write time, so a stored time says when the host was asked.
//! - PR fields: a response with an older `updatedAt` never overwrites newer
//!   fields. With an equal `updatedAt`, the later-started fetch wins.
//! - Review and CI details: finished CI does not change `updatedAt`, so
//!   details are ordered by fetch start alone. A fetch that started before the
//!   stored details were fetched never overwrites them. A record without
//!   details keeps the old details and their old time.
//! - Section members are removed only by a complete fetch, by set
//!   difference (members this fetch did not see), never by comparing clocks.
//! - A fetch that started before the section's last successful fetch changes
//!   no membership and no freshness: it is older news.
//! - Every attempt, successful or failed, is recorded in `sync_state`, so the
//!   UI can say how fresh a section is and whether the last attempt failed.

use gic_proto::{CiState, Host, PrId, PrState, ReviewDecision};
use std::path::Path;
use std::sync::LazyLock;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use crate::landed::RevertRead;
use crate::{Error, Result};

/// PRs in no section are deleted after this long without a fetch or open.
pub const RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRecord {
    pub db_id: u64,
    pub node_id: String,
    /// `owner/name`. Mutable; the key is `db_id`.
    pub full_name: String,
    pub is_private: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct Label {
    pub name: String,
    /// Hex colour without `#`, as GitHub sends it.
    pub color: String,
}

/// What the host said about one PR in one response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrRecord {
    pub repo: RepoRecord,
    pub number: u64,
    pub node_id: String,
    pub title: String,
    pub body: String,
    /// The answer gave the body (#931). `false`: `body` is empty and
    /// means nothing; the stored body stays.
    pub body_known: bool,
    /// `None`: GitHub gave no account. A deleted account reads as
    /// GitHub's `ghost` user (NEX-237).
    pub author_login: Option<String>,
    /// As GitHub types the account (NEX-237).
    pub author_kind: gic_proto::AuthorKind,
    /// The author's tie to the repo (GitHub's `authorAssociation`),
    /// verbatim; `None`: not known.
    pub author_association: Option<String>,
    pub state: PrState,
    pub is_draft: bool,
    pub labels: Vec<Label>,
    /// The answer gave a label list (#931). `false`: `labels` is empty
    /// and means nothing; a stored PR keeps its labels, but they are no
    /// longer known whole.
    pub labels_known: bool,
    /// `labels` holds every label of the PR (#931). `false`: the list
    /// holds only the labels the answer gave (a `null` label, or more
    /// labels than one page); a missing label is not known. It is
    /// stored as given.
    pub labels_whole: bool,
    pub comments_count: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    /// The host's `updated_at`, verbatim (ADR 0004).
    pub host_updated_at: String,
    /// `None`: this response did not include review and CI details.
    pub details: Option<PrDetails>,
}

/// Review and CI state as fetched. `None` inside means the host reported none
/// (no review required, no checks), not "unknown".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrDetails {
    pub review_decision: Option<ReviewDecision>,
    /// `false`: the answer gave a decision gic cannot read (then
    /// `review_decision` is `None`, and means nothing) (NEX-90).
    pub review_known: bool,
    pub ci_state: Option<CiState>,
    /// `false`: the answer did not say what the head's CI is (then
    /// `ci_state` is `None`, and means nothing) (NEX-75).
    pub ci_known: bool,
    /// The head commit's date, for "CI history may have expired".
    pub head_at_ms: Option<i64>,
    pub head_sha: Option<String>,
    /// The branch the PR targets; `None` when not asked for.
    pub base_ref: Option<String>,
    /// The PR's head branch name, when the branch is in the PR's own repo
    /// (NEX-170); `None` when not asked for, or a fork's branch. Host
    /// text: check it before any use (`web::checked_branch`).
    pub head_ref: Option<String>,
    /// The viewer's latest submitted review. Outer `None`: not asked for
    /// (unknown); inner `None`: never reviewed.
    pub my_review: Option<Option<crate::review::ReviewedAt>>,
    /// The PR's place in its stack (NEX-39). Outer `None`: not asked for;
    /// inner `None`: not in a stack.
    pub stack: Option<Option<crate::stack::Place>>,
    /// GitHub's `isReadByViewer` (NEX-119). Outer `None`: not asked for;
    /// inner `None`: GitHub did not say.
    pub read_by_viewer: Option<Option<bool>>,
    /// What reviewers said (NEX-151). Outer `None`: not asked for; inner
    /// `None`: the answer cannot say (a cut list, a state new to gic).
    pub opinions: Option<Option<crate::review::Opinions>>,
    /// Lines added and removed, and files changed, for `head_sha`
    /// (NEX-160). Outer `None`: not asked for; inner `None`: the answer
    /// cannot say.
    pub size: Option<Option<Size>>,
    /// GitHub's `mergeable` for `head_sha` (NEX-160). Outer `None`: not
    /// asked for; inner `None`: a value new to gic.
    pub mergeable: Option<Option<gic_proto::Mergeable>>,
    /// GitHub's `autoMergeRequest` for `head_sha` (#928): `Off` or `On`,
    /// from the list or the detail, so it ages with the newest read.
    /// `None`: not asked for (`AutoMerge::NotKnown` is stored as that).
    pub auto_merge: Option<crate::merge::AutoMerge>,
}

/// A PR's size as GitHub counts it (NEX-160): `additions`, `deletions`
/// and `changedFiles` of the head against the merge base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
}

/// One check on a PR's head commit, as the host reported it. Status and
/// conclusion are kept verbatim; the view maps the values it knows and
/// shows others as unknown (NEX-26).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRecord {
    /// Stable within the PR: `run:<database ID>` or `status:<node ID>`.
    pub key: String,
    pub kind: CheckKind,
    pub name: String,
    /// The workflow of a check run, if any.
    pub workflow: Option<String>,
    /// The event that started a check run's workflow (`push`,
    /// `pull_request`, …), verbatim; `None` for other checks (NEX-89).
    pub event: Option<String>,
    /// A check run's status (`QUEUED`, `IN_PROGRESS`, `COMPLETED`, …).
    /// `None` for commit statuses.
    pub status: Option<String>,
    /// A check run's conclusion, or a commit status's state.
    pub conclusion: Option<String>,
    pub started_at_ms: Option<i64>,
    pub completed_at_ms: Option<i64>,
    pub url: Option<String>,
    /// A check run's workflow run attempt: 1 for the first run, more
    /// after a re-run (NEX-406). `None` for other checks, and for checks
    /// stored before gic read it.
    pub attempt: Option<u32>,
    /// What the check says it found: a check run's output title or a
    /// commit status's description, verbatim (NEX-406). `None`: GitHub
    /// gave none, or the check was stored before gic read it.
    pub description: Option<String>,
    /// The database ID of the app that made a check run
    /// (`checkSuite.app.databaseId`): it tells two apps' checks of one
    /// name apart, and a rename keeps it (NEX-396). `None` for a commit
    /// status, when GitHub gave no app, or for a check stored before gic
    /// read it.
    pub app_id: Option<u64>,
    /// GitHub's word that the check must pass before this PR can merge
    /// (`isRequired`, #634). `None`: not asked (a background batch read,
    /// which has no single PR to ask for), or stored before gic asked.
    pub is_required: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckKind {
    /// A GitHub Actions or app check run.
    Run,
    /// A classic commit status.
    Status,
}

/// One review comment in a thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentRecord {
    pub db_id: u64,
    /// `None`: GitHub gave no account. A deleted account reads as
    /// GitHub's `ghost` user (NEX-237).
    pub author_login: Option<String>,
    /// As GitHub types the account (NEX-237).
    pub author_kind: gic_proto::AuthorKind,
    pub body: String,
    /// When the author wrote it. A comment of a review is drafted
    /// first, and others see it only when the review is sent.
    pub created_at_ms: i64,
    /// When GitHub sent it, and others could first see it (NEX-318).
    /// `None`: not sent (the viewer's own pending review), or stored
    /// before gic read it. Read it through `sent_at_ms`.
    pub published_at_ms: Option<i64>,
    /// The diff lines the comment was written on, as GitHub sends them.
    pub diff_hunk: String,
    /// The author's tie to the repo (`OWNER`, `MEMBER`, `COLLABORATOR`,
    /// `CONTRIBUTOR`, `NONE`, …), verbatim; `None`: stored before NEX-81.
    pub author_association: Option<String>,
    /// `SUBMITTED` or `PENDING` (the viewer's own unsent review),
    /// verbatim; `None`: stored before NEX-81.
    pub state: Option<String>,
    /// GitHub hid ("minimized") the comment (NEX-161); `None`: not asked.
    pub minimized: Option<bool>,
    /// Why, as GitHub words it (`OUTDATED`, `spam`, …); only when hidden.
    pub minimized_reason: Option<String>,
}

impl CommentRecord {
    /// When others could first see the comment (NEX-318): what "new"
    /// compares, the order `pr threads` pages in, and the age a view
    /// shows. The later of GitHub's `publishedAt` and `created_at_ms`:
    /// GitHub can date `publishedAt` before the comment existed
    /// (Project-Tick/MeshMC#9: comment 3855647048 written at 20:22:41,
    /// `publishedAt` 20:11:57, the review it joined; rust-lang/rust
    /// #166005: 1 s), and nobody saw it before it was written. With no
    /// `publishedAt`, `created_at_ms`: a row stored before gic read it
    /// then reads as before, and a pending comment is seen only by its
    /// author, since it was drafted.
    pub fn sent_at_ms(&self) -> i64 {
        self.published_at_ms
            .map_or(self.created_at_ms, |p| p.max(self.created_at_ms))
    }
}

/// One comment of a PR's conversation, not on a line (NEX-161).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationComment {
    pub db_id: u64,
    /// `None`: GitHub gave no account. A deleted account reads as
    /// GitHub's `ghost` user (NEX-237).
    pub author_login: Option<String>,
    /// As GitHub types the account (NEX-237).
    pub author_kind: gic_proto::AuthorKind,
    /// The author's tie to the repo (GitHub's `authorAssociation`),
    /// verbatim; `None`: not known.
    pub author_association: Option<String>,
    pub body: String,
    pub created_at_ms: i64,
    /// GitHub hid ("minimized") it; the text stays.
    pub minimized: bool,
    /// Why, as GitHub words it; only when hidden.
    pub minimized_reason: Option<String>,
}

/// A PR's last conversation comments, oldest first, and the host's count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub comments: Vec<ConversationComment>,
    /// More than `comments.len()` when the list was cut.
    pub total: u64,
    /// The PR's last reviews with their text (NEX-372). `None`: not
    /// asked (a read from before NEX-372), which is not "no reviews".
    pub reviews: Option<ReviewWords>,
}

/// One sent review of a PR with its text (NEX-372), for `:next`'s
/// `asked`: a review's text can ask me, and any review of mine is my
/// word (a reply in a thread is a review too). Host text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewWord {
    /// `None`: GitHub gave no account.
    pub author_login: Option<String>,
    /// As GitHub types the account (NEX-237).
    pub author_kind: gic_proto::AuthorKind,
    /// `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`, `DISMISSED`,
    /// verbatim.
    pub state: String,
    /// The review's text; empty for most replies in a thread.
    pub body: String,
    /// When GitHub sent it (host time).
    pub submitted_at_ms: i64,
    /// GitHub hid ("minimized") it; the text stays.
    pub minimized: bool,
}

/// A PR's last sent reviews, oldest first (GitHub's `reviews(last:
/// 50)`). A pending review (only its writer sees it) is not a word: it
/// is left out of the list and of the count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewWords {
    pub reviews: Vec<ReviewWord>,
    /// More than `reviews.len()` when the list was cut.
    pub total: u64,
}

/// One review thread on a file line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRecord {
    pub node_id: String,
    pub path: String,
    /// The line in the current diff. `None` when the thread is outdated.
    pub line: Option<u64>,
    pub original_line: Option<u64>,
    pub start_line: Option<u64>,
    /// `LEFT` or `RIGHT`, verbatim.
    pub diff_side: Option<String>,
    pub is_resolved: bool,
    pub is_outdated: bool,
    pub comments: Vec<CommentRecord>,
    /// Comments the host reported; can exceed `comments.len()`.
    pub comments_total: u64,
    /// Whether the token's user may resolve the thread; `None`: stored
    /// before NEX-81. GitHub says `false` for a resolved thread.
    pub viewer_can_resolve: Option<bool>,
    /// Whether the token's user may unresolve the thread; `None`: not
    /// asked, or stored before NEX-199. GitHub says `false` for a thread
    /// that is not resolved.
    pub viewer_can_unresolve: Option<bool>,
}

impl ThreadRecord {
    /// Where the thread is, for people: `src/session.rs:84`, the path
    /// cleaned (host text), the line of the diff or else the original
    /// line (an outdated thread).
    pub fn place(&self) -> String {
        let line = self
            .line
            .or(self.original_line)
            .map_or(String::new(), |l| format!(":{l}"));
        format!("{}{line}", crate::text::clean(&self.path))
    }
}

/// The latest review of one reviewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRecord {
    pub author_login: Option<String>,
    /// As GitHub types the account (NEX-237).
    pub author_kind: gic_proto::AuthorKind,
    /// The author's tie to the repo (GitHub's `authorAssociation`),
    /// verbatim; `None`: not known.
    pub author_association: Option<String>,
    /// `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`, …, verbatim.
    pub state: String,
    pub submitted_at_ms: Option<i64>,
    /// The review's text, verbatim (NEX-151). `None`: not asked.
    pub body: Option<String>,
    /// The commit the review was on (#672). Outer `None`: not asked (a
    /// read that does not ask, or one stored before gic asked); inner
    /// `None`: GitHub names none.
    pub commit: Option<Option<String>>,
}

/// Each latest approval or change request of a reviewer with write
/// access (NEX-151): GitHub's `latestOpinionatedReviews`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opinionated {
    pub reviews: Vec<ReviewRecord>,
    /// The host's count; more than `reviews.len()` when the list was cut.
    pub total: u64,
}

/// The viewer's own review that is not sent yet (#676): GitHub's
/// `PENDING` review. Only its writer sees it, so it is the account's.
/// Times are GitHub's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingReviewRecord {
    /// The host's node ID of the review.
    pub id: String,
    /// The comments in it, as the host counts them.
    pub comments: u64,
    /// When it was started (`createdAt`).
    pub created_at_ms: i64,
    /// When it last changed (`updatedAt`).
    pub updated_at_ms: i64,
}

/// Everything one detail fetch said about a PR (NEX-26).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrDetailRecord {
    pub pr: PrRecord,
    /// The PR's base commit as GitHub gives it (`baseRefOid`): the base at
    /// the PR's last update, which the commit list follows (NEX-382).
    /// `None`: not asked.
    pub base_oid: Option<String>,
    /// The commit its merge put on the base branch; `None` when the host
    /// gives none (not merged) (NEX-51).
    pub merge_oid: Option<String>,
    pub checks: Vec<CheckRecord>,
    /// Checks the host reported; can exceed `checks.len()`.
    pub checks_total: u64,
    /// Workflows that wait for a maintainer's approval before they run
    /// (NEX-89). Outer `None`: not read; inner `None`: too many check
    /// suites to count them.
    pub waiting: Option<Option<u64>>,
    /// What GitHub said about merging (NEX-79); `None`: not asked.
    pub merge: Option<crate::merge::MergeFacts>,
    /// Each reviewer's latest review, comments too (`latestReviews`).
    pub reviews: Vec<ReviewRecord>,
    /// Each reviewer's latest approval or change request (NEX-151).
    /// `None`: not asked.
    pub opinions: Option<Opinionated>,
    /// Logins or `org/team` slugs whose review is requested.
    pub requested_reviewers: Vec<String>,
    pub requested_total: u64,
    pub threads: Vec<ThreadRecord>,
    /// Threads the host reported; can exceed `threads.len()`.
    pub threads_total: u64,
    /// The commit each thread was written on, by its node ID: its first
    /// comment's `originalCommit` (NEX-33). `None` when GitHub named
    /// none. A thread missing here: not asked.
    pub thread_commits: std::collections::BTreeMap<String, Option<String>>,
    /// The PR's commits' messages, for search (NEX-32). `None`: not asked;
    /// the stored ones stay.
    pub commits: Option<PrCommits>,
    /// The layers of the PR's stack (NEX-39). `None`: not asked, or not in
    /// a stack.
    pub stack_layers: Option<crate::stack::Layers>,
    /// The conversation's last comments (NEX-161). `None`: not asked.
    pub conversation: Option<Conversation>,
    /// When the PR ended and its first reviews, for its life line
    /// (NEX-263). `None`: not asked.
    pub life: Option<crate::life::Life>,
    /// The viewer's unsent review (#676). Outer `None`: not asked, which
    /// is not "none"; inner `None`: the viewer has none.
    pub pending_review: Option<Option<PendingReviewRecord>>,
}

/// The messages of a PR's commits: the first 100, and how many it has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrCommits {
    pub messages: Vec<CommitMessage>,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitMessage {
    pub oid: String,
    pub message: String,
}

/// A PR whose workflows that wait for approval are to be read (NEX-89).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingDue {
    pub node_id: String,
    pub id: PrId,
    /// The row's CI is "not checked" until the read (#658).
    pub hides: bool,
    /// The head the read is for.
    pub head_sha: String,
    /// A read from this time on is final for a head with no checks (#713).
    pub settles_at_ms: i64,
    /// Due only because the stored read came before that time.
    pub early: bool,
}

/// How long after a PR's last update (a push is one) the host may not
/// have made the head's check suites yet (#713).
pub const SETTLES_MS: i64 = 2 * 60 * 1000;

/// One successful fetch of a saved section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionFetch {
    /// Stable key of the section's normalized query.
    pub section_key: String,
    /// When the fetch started (`time::now_ms` once, before the first
    /// request). Every row this fetch writes carries this time.
    pub started_ms: i64,
    /// When the last page arrived, by the same clock (NEX-103).
    pub finished_ms: i64,
    /// True only if every page loaded and the host said the result is
    /// complete. Only a complete fetch may remove members.
    pub complete: bool,
    /// Matches the host reported; can exceed `prs.len()`.
    pub total: u64,
    pub prs: Vec<PrRecord>,
    /// PRs an organization kept from the token (NEX-63).
    pub hidden: Option<crate::provider::Hidden>,
    /// Every page loaded in one stable walk; with `hidden`, the hidden PRs
    /// are the only ones missing (NEX-140). True when `complete` is.
    pub read_all: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FetchResult {
    pub inserted: usize,
    pub updated: usize,
    /// PR rows whose fields were kept because the stored row was newer.
    pub skipped_older: usize,
    pub members_removed: usize,
    /// True if this fetch started before the section's last successful
    /// fetch, so membership and freshness were left alone.
    pub outdated: bool,
}

pub(super) fn record_section_fetch(
    conn: &mut Connection,
    host: &Host,
    fetch: &SectionFetch,
) -> Result<FetchResult> {
    let started = fetch.started_ms;
    let scope = section_scope(&fetch.section_key);
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;

    let (last_synced, last_attempt): (Option<i64>, Option<i64>) = tx
        .query_row(
            "SELECT last_synced_at_ms, last_attempt_at_ms FROM sync_state WHERE scope = ?1",
            [&scope],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read section state", e))?
        .unwrap_or_default();
    let stepped = last_synced.is_some_and(|last| clock_stepped(started, last));
    // Not older news than the last attempt: this success replaces its
    // error, also after the clock went back (NEX-117).
    let newest_attempt = last_attempt.is_none_or(|last| !older(started, last));
    if stepped {
        tracing::warn!("the clock stepped back: this fetch counts as the newest");
    }
    let outdated = last_synced.is_some_and(|last| older(started, last));

    let mut result = FetchResult {
        outdated,
        ..FetchResult::default()
    };
    let mut seen = Vec::with_capacity(fetch.prs.len());
    for pr in &fetch.prs {
        let outcome = upsert_pr(&tx, host, pr, started)?;
        match outcome.change {
            Change::Inserted => result.inserted += 1,
            Change::Updated => result.updated += 1,
            Change::SkippedOlder => result.skipped_older += 1,
        }
        seen.push(outcome.pk);
    }

    if !outdated {
        for pk in &seen {
            add_member(&tx, &fetch.section_key, *pk, started)?;
        }
        if fetch.complete {
            let seen_json = serde_json::to_string(&seen).expect("integers serialize");
            result.members_removed = tx
                .execute(
                    "DELETE FROM section_members
                     WHERE section_key = ?1
                       AND pr_pk NOT IN (SELECT value FROM json_each(?2))",
                    params![fetch.section_key, seen_json],
                )
                .map_err(|e| Error::cache("remove section members", e))?;
        }
        tx.execute(
            "INSERT INTO sync_state (scope, last_synced_at_ms, last_attempt_at_ms,
                                     last_complete, last_total, last_error, last_error_code,
                                     hidden_count, hidden_why, hidden_hint, last_synced_end_ms,
                                     last_read_all)
             VALUES (?1, ?2, ?2, ?3, ?4, NULL, NULL, ?5, ?6, ?7, ?9, ?11)
             ON CONFLICT (scope) DO UPDATE SET
               last_synced_at_ms = excluded.last_synced_at_ms,
               last_synced_end_ms = excluded.last_synced_end_ms,
               hidden_count = excluded.hidden_count,
               hidden_why = excluded.hidden_why,
               hidden_hint = excluded.hidden_hint,
               last_attempt_at_ms = CASE WHEN ?8 OR ?10 THEN excluded.last_attempt_at_ms
                                         ELSE max(coalesce(last_attempt_at_ms, 0),
                                                  excluded.last_attempt_at_ms) END,
               last_complete = excluded.last_complete,
               last_read_all = excluded.last_read_all,
               last_total = excluded.last_total,
               last_error = CASE WHEN ?10 THEN NULL ELSE last_error END,
               last_error_code = CASE WHEN ?10 THEN NULL ELSE last_error_code END,
               next_allowed_at_ms = CASE WHEN ?10 THEN NULL ELSE next_allowed_at_ms END",
            params![
                scope,
                started,
                fetch.complete,
                to_i64(fetch.total, "total")?,
                fetch
                    .hidden
                    .as_ref()
                    .map(|h| to_i64(h.count, "hidden count"))
                    .transpose()?,
                fetch.hidden.as_ref().map(|h| h.why.as_str()),
                fetch.hidden.as_ref().map(|h| h.hint.as_str()),
                stepped,
                // A clock step inside the fetch cannot end it before it began.
                fetch.finished_ms.max(started),
                newest_attempt,
                fetch.read_all || fetch.complete,
            ],
        )
        .map_err(|e| Error::cache("record section state", e))?;
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(result)
}

/// Run a write through the connection's statement cache. A write that
/// loops over PRs, checks or comments then prepares each statement once,
/// not once per row (NEX-219).
/// The columns a detail read stores past each key (#418), in the order
/// of the upsert's values. The upsert sets them, and writes a row only when
/// one differs: one list, so no column can be left out of the test.
pub(super) const THREAD_COLUMNS: [&str; 13] = [
    "pr_pk",
    "path",
    "line",
    "original_line",
    "start_line",
    "diff_side",
    "is_resolved",
    "is_outdated",
    "comments_total",
    "viewer_can_resolve",
    "viewer_can_unresolve",
    "commit_known",
    "commit_oid",
];
pub(super) const COMMENT_COLUMNS: [&str; 11] = [
    "thread_node_id",
    "author_login",
    "author_kind",
    "body",
    "created_at_ms",
    "diff_hunk",
    "author_association",
    "state",
    "is_minimized",
    "minimized_reason",
    "published_at_ms",
];
static THREAD_UPSERT: LazyLock<String> =
    LazyLock::new(|| upsert("review_threads", "thread_node_id", &THREAD_COLUMNS));
static COMMENT_UPSERT: LazyLock<String> =
    LazyLock::new(|| upsert("review_comments", "comment_db_id", &COMMENT_COLUMNS));
/// The same for the checks of a detail, and for the finished runs that
/// stay in `check_history` (#987).
pub(super) const CHECK_COLUMNS: [&str; 13] = [
    "kind",
    "name",
    "workflow",
    "status",
    "conclusion",
    "started_at_ms",
    "completed_at_ms",
    "url",
    "event",
    "attempt",
    "description",
    "app_id",
    "is_required",
];
pub(super) const CHECK_HISTORY_COLUMNS: [&str; 7] = [
    "name",
    "workflow",
    "head_oid",
    "conclusion",
    "started_at_ms",
    "completed_at_ms",
    "app_id",
];
static CHECK_UPSERT: LazyLock<String> =
    LazyLock::new(|| upsert("pr_checks", "pr_pk, check_key", &CHECK_COLUMNS));
static CHECK_HISTORY_UPSERT: LazyLock<String> = LazyLock::new(|| {
    upsert(
        "check_history",
        "repo_db_id, check_key",
        &CHECK_HISTORY_COLUMNS,
    )
});

/// Insert a row, or update the stored one when a column differs: an
/// unchanged row is not written, and fires no trigger. `key`: the primary
/// key's columns, whose values come first.
fn upsert(table: &str, key: &str, columns: &[&str]) -> String {
    let list =
        |f: &dyn Fn(&str) -> String| columns.iter().map(|c| f(c)).collect::<Vec<_>>().join(", ");
    let values = (1..=key.split(", ").count() + columns.len())
        .map(|n| format!("?{n}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "INSERT INTO {table} ({key}, {}) VALUES ({values})
         ON CONFLICT ({key}) DO UPDATE SET {}
         WHERE ({}) IS NOT ({})",
        list(&|c| c.to_owned()),
        list(&|c| format!("{c} = excluded.{c}")),
        list(&|c| format!("{table}.{c}")),
        list(&|c| format!("excluded.{c}")),
    )
}

pub(super) fn execute_cached(
    conn: &Connection,
    sql: &str,
    values: impl rusqlite::Params,
) -> rusqlite::Result<usize> {
    conn.prepare_cached(sql)?.execute(values)
}

/// A PR's body, in its own table (step 58): in the PR row it made each
/// read of the row's later columns walk the body's pages. No row: the
/// body is empty. An unchanged body is not written again, so a sync that
/// changes only facts does not rewrite it or its search terms.
fn record_body(tx: &Connection, pk: i64, body: &str) -> rusqlite::Result<usize> {
    if body.is_empty() {
        execute_cached(tx, "DELETE FROM pr_bodies WHERE pr_pk = ?1", [pk])
    } else {
        execute_cached(
            tx,
            "INSERT INTO pr_bodies (pr_pk, body) VALUES (?1, ?2)
             ON CONFLICT (pr_pk) DO UPDATE SET body = excluded.body
             WHERE body IS NOT excluded.body",
            params![pk, body],
        )
    }
}

fn add_member(tx: &Connection, section_key: &str, pk: i64, started: i64) -> Result<()> {
    execute_cached(
        tx,
        "INSERT INTO section_members (section_key, pr_pk, first_seen_ms, last_seen_ms)
         VALUES (?1, ?2, ?3, ?3)
         ON CONFLICT (section_key, pr_pk) DO UPDATE SET
           last_seen_ms = max(last_seen_ms, excluded.last_seen_ms),
           first_seen_ms = min(first_seen_ms, excluded.first_seen_ms)
         -- An earlier walk that ends after a later walk's page (review of
         -- #799): the row was in the earlier list too.
         WHERE excluded.last_seen_ms > last_seen_ms
            OR excluded.first_seen_ms < first_seen_ms",
        params![section_key, pk, started],
    )
    .map_err(|e| Error::cache("record section member", e))?;
    Ok(())
}

/// Store one search page of a section's sync (NEX-169, every sync since
/// NEX-220): its PRs and their membership, in one transaction, so the list
/// shows them before the walk ends. Nothing of the sync's state: the
/// section is not synced until the whole result is stored, and a page
/// prunes nothing. Each row is an upsert with the walk's start time, so a
/// newer stored row stays. A page of a walk that started before the
/// section's last stored sync changes nothing: that sync pruned what left.
/// Returns whether it stored the page.
pub(super) fn record_section_page(
    conn: &mut Connection,
    host: &Host,
    section_key: &str,
    started: i64,
    prs: &[PrRecord],
) -> Result<bool> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let synced: Option<i64> = tx
        .query_row(
            "SELECT last_synced_at_ms FROM sync_state WHERE scope = ?1",
            [section_scope(section_key)],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("read section state", e))?
        .flatten();
    if synced.is_some_and(|last| older(started, last)) {
        return Ok(false);
    }
    for pr in prs {
        let pk = upsert_pr(&tx, host, pr, started)?.pk;
        add_member(&tx, section_key, pk, started)?;
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(true)
}

/// Record a failed fetch. Keeps the last good data and its time; the UI shows
/// both the age of that data and the failure. An attempt older than the last
/// success is ignored: that news is already superseded.
pub(super) fn record_section_failure(
    conn: &Connection,
    section_key: &str,
    started_ms: i64,
    code: &str,
    message: &str,
    next_allowed_ms: Option<i64>,
) -> Result<()> {
    record_scope_failure(
        conn,
        &section_scope(section_key),
        started_ms,
        code,
        message,
        next_allowed_ms,
    )
}

/// `record_section_failure` for any `sync_state` scope: a section's, or
/// an issue tab's (NEX-421).
pub(super) fn record_scope_failure(
    conn: &Connection,
    scope: &str,
    started_ms: i64,
    code: &str,
    message: &str,
    next_allowed_ms: Option<i64>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_state (scope, last_attempt_at_ms, last_error, last_error_code,
                                 next_allowed_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (scope) DO UPDATE SET
           -- Never before the last success (a schema rule): after a clock
           -- step the stored times stay, and the error still shows.
           last_attempt_at_ms = max(coalesce(sync_state.last_attempt_at_ms, 0),
                                    excluded.last_attempt_at_ms),
           last_error = excluded.last_error,
           last_error_code = excluded.last_error_code,
           next_allowed_at_ms = excluded.next_allowed_at_ms
         -- Not older news than the last sync or attempt (`older`): a stored
         -- time more than a clock step ahead means the clock went back,
         -- and this failure is the newer news (NEX-117).
         WHERE NOT (excluded.last_attempt_at_ms < coalesce(sync_state.last_synced_at_ms, 0)
                    AND coalesce(sync_state.last_synced_at_ms, 0)
                        - excluded.last_attempt_at_ms <= ?6)
           AND NOT (excluded.last_attempt_at_ms < coalesce(sync_state.last_attempt_at_ms, 0)
                    AND coalesce(sync_state.last_attempt_at_ms, 0)
                        - excluded.last_attempt_at_ms <= ?6)",
        params![
            scope,
            started_ms,
            message,
            code,
            next_allowed_ms,
            CLOCK_STEP_MS
        ],
    )
    .map_err(|e| Error::cache("record section failure", e))?;
    Ok(())
}

/// Store PR states read alone, in one read that started at `read_ms`
/// (#661): the state, when it was read, and what the fetch had said
/// (`state_fetched`), nothing else. The states of a
/// newer fetch or read stay, and a merged PR stays merged. Returns how
/// many rows changed their state.
fn put_states(
    conn: &Connection,
    states: &[(String, gic_proto::PrState)],
    read_ms: i64,
) -> Result<usize> {
    let mut changed = 0;
    for (node_id, state) in states {
        let was: Option<String> = conn
            .query_row(
                "SELECT state FROM pull_requests WHERE node_id = ?1",
                [node_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| Error::cache("look up a PR state", e))?;
        let stored = execute_cached(
            conn,
            "UPDATE pull_requests SET state = ?2, state_read_ms = ?3,
               state_fetched = nullif(coalesce(state_fetched, state), ?2)
             WHERE node_id = ?1 AND (state <> 'merged' OR ?2 = 'merged')
               AND (fetched_at_ms <= ?3 OR fetched_at_ms > ?3 + ?4)
               AND (coalesce(state_read_ms, 0) <= ?3 OR state_read_ms > ?3 + ?4)",
            params![node_id, state.as_str(), read_ms, CLOCK_STEP_MS],
        )
        .map_err(|e| Error::cache("store a PR state", e))?;
        if stored > 0 && was.as_deref() != Some(state.as_str()) {
            changed += 1;
        }
    }
    Ok(changed)
}

/// When each PR's state is due again (#661), by node ID.
fn put_next(conn: &Connection, asked: &[(String, i64)]) -> Result<()> {
    for (node_id, next_ms) in asked {
        execute_cached(
            conn,
            "UPDATE pull_requests SET state_next_ms = ?2 WHERE node_id = ?1",
            params![node_id, next_ms],
        )
        .map_err(|e| Error::cache("store when a PR state is due", e))?;
    }
    Ok(())
}

/// See `Cache::claim_left_states`. One transaction: the rows are of the
/// moment the claim is taken, so two processes never ask for one row.
pub(super) fn claim_left_states(
    conn: &mut Connection,
    now_ms: i64,
    until_ms: i64,
    limit: usize,
) -> Result<Vec<String>> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let due = super::read::left_states_due(&tx, now_ms, limit)?;
    if due.is_empty() || !claim_scope(&tx, "states", now_ms, until_ms, false)? {
        return Ok(Vec::new());
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(due)
}

/// See `Cache::record_left_states`.
pub(super) fn record_left_states(
    conn: &mut Connection,
    asked: &[(String, i64)],
    states: &[(String, gic_proto::PrState)],
    read_ms: i64,
) -> Result<usize> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let changed = put_states(&tx, states, read_ms)?;
    put_next(&tx, asked)?;
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(changed)
}

/// See `Cache::drop_members`. One transaction: a reader never sees half.
pub(super) fn drop_members(
    conn: &mut Connection,
    section_key: &str,
    node_ids: &[String],
    started_ms: i64,
    states: &[(String, gic_proto::PrState)],
    asked: &[(String, i64)],
    read_ms: i64,
) -> Result<usize> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    put_states(&tx, states, read_ms)?;
    put_next(&tx, asked)?;
    let left = delete_members(&tx, section_key, node_ids, started_ms)?;
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(left)
}

fn delete_members(
    conn: &Connection,
    section_key: &str,
    node_ids: &[String],
    started_ms: i64,
) -> Result<usize> {
    let ids = serde_json::to_string(node_ids).expect("strings serialize");
    conn.execute(
        "DELETE FROM section_members
         WHERE section_key = ?1 AND last_seen_ms < ?3
           AND pr_pk IN (SELECT pk FROM pull_requests
                         WHERE node_id IN (SELECT value FROM json_each(?2)))
           AND NOT EXISTS (SELECT 1 FROM sync_state
                           WHERE scope = ?4 AND last_synced_at_ms > ?3)",
        params![section_key, ids, started_ms, section_scope(section_key)],
    )
    .map_err(|e| Error::cache("drop section members", e))
}

/// The tables that hold one repo's history, parents first (NEX-92).
/// `landed_events` has no repo column: its rows follow their events.
/// `landed_sync` comes after the chain: its frontier must be a chain row.
/// A table with a foreign key to one of these loses its rows with them:
/// it belongs here or in `HISTORY_KEPT` (#987;
/// `a_resync_forgets_no_table_under_the_history` fails otherwise).
pub(super) const HISTORY: &[&str] = &[
    "events",
    "event_sync",
    "landed_events",
    "landed_commits",
    "landed_revert_targets",
    "kept_releases",
    "main_chain",
    "chain_revert_targets",
    "landed_sync",
    "release_tags",
    "workflow_runs",
];

/// Tables under `events` that a resync does not read (#987): the stored
/// rows, keyed by `event_key`, stay with their events.
pub(super) const HISTORY_KEPT: &[&str] = &["event_pr_reads"];

/// Replace one repo's history (events and landings) with the one built in
/// the cache file at `fresh`, in one transaction (NEX-92): a reader sees
/// the old rows or the new ones, never a mix. The new events get new
/// numbers after the stored ones, and the cache gets a new ID, so every
/// agent cursor answers `cursor_gone` once and lists again. Returns the
/// events and landed commits now stored for the repo.
///
/// The fresh read reaches back only as far as its `complete_since_ms`. A
/// stored event from before then stays, with its number (#987): events
/// never change, and no later sync reads past `events::HISTORY`. Its
/// landing stays too when it is older than `landed::REACH`; a newer one
/// is mapped again, as the new chain does not hold it.
pub(super) fn swap_repo_history(
    conn: &mut Connection,
    fresh: &Path,
    repo_db_id: u64,
) -> Result<(usize, usize)> {
    let fresh = fresh
        .to_str()
        .ok_or_else(|| Error::Internal("the resync file has no UTF-8 path".into()))?;
    conn.execute("ATTACH DATABASE ?1 AS fresh", [fresh])
        .map_err(|e| Error::cache("attach the resync file", e))?;
    let swapped = swap_in(conn, to_i64(repo_db_id, "repo ID")?);
    let detached = conn
        .execute("DETACH DATABASE fresh", [])
        .map_err(|e| Error::cache("detach the resync file", e));
    let counts = swapped?;
    detached?;
    Ok(counts)
}

fn swap_in(conn: &mut Connection, repo: i64) -> Result<(usize, usize)> {
    let err = |what: &'static str| move |e| Error::cache(what, e);
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(err("begin the swap"))?;
    // The rows of `table` that belong to the repo, in database `db`.
    let of_repo = |db: &str, table: &str| {
        if table == "landed_events" {
            format!("event_key IN (SELECT event_key FROM {db}.events WHERE repo_db_id = {repo})")
        } else {
            format!("repo_db_id = {repo}")
        }
    };
    // NEX-440: a run's first attempt as gic saw it. The new read cannot
    // give it back for a run that was re-run since, so keep it.
    tx.execute_batch(&format!(
        "CREATE TEMP TABLE kept_first AS
           SELECT run_id, first_started_ms, first_ended_ms, first_conclusion
           FROM main.workflow_runs
           WHERE repo_db_id = {repo}
             AND (first_started_ms IS NOT NULL OR first_ended_ms IS NOT NULL)"
    ))
    .map_err(err("keep the first attempts"))?;
    // #987: the events the fresh read did not reach, and whether the
    // landing of each stays: never for a commit that the fresh read landed.
    let reach = crate::landed::REACH.as_millis();
    tx.execute_batch(&format!(
        "CREATE TEMP TABLE kept_events AS
           SELECT e.event_key, e.occurred_at_ms < s.last_attempt_ms - {reach} AS landing
           FROM main.events e JOIN fresh.event_sync s ON s.repo_db_id = e.repo_db_id
           WHERE e.repo_db_id = {repo} AND e.occurred_at_ms <= s.complete_since_ms
             AND e.event_key NOT IN (SELECT event_key FROM fresh.events);
         CREATE UNIQUE INDEX temp.kept_events_key ON kept_events (event_key);"
    ))
    .map_err(err("keep the older events"))?;
    for table in HISTORY_KEPT {
        tx.execute_batch(&format!(
            "CREATE TEMP TABLE kept_{table} AS
               SELECT * FROM main.{table} WHERE repo_db_id = {repo};"
        ))
        .map_err(err("keep what was read of the events"))?;
    }
    let landing = "SELECT event_key FROM temp.kept_events WHERE landing";
    for table in HISTORY.iter().rev() {
        let stays = match *table {
            "events" => "event_key IN (SELECT event_key FROM temp.kept_events)".to_owned(),
            "landed_events" => format!("event_key IN ({landing})"),
            "landed_commits" => format!(
                "event_key IN ({landing})
                 AND oid NOT IN (SELECT oid FROM fresh.landed_commits WHERE repo_db_id = {repo})"
            ),
            // They go with their landing or chain row.
            "landed_revert_targets" | "chain_revert_targets" | "kept_releases" => continue,
            _ => "false".to_owned(),
        };
        tx.execute(
            &format!(
                "DELETE FROM main.{table} WHERE {} AND NOT ({stays})",
                of_repo("main", table)
            ),
            [],
        )
        .map_err(err("remove the old history"))?;
    }
    let first_seq: i64 = tx
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM main.meta WHERE key = 'event_seq'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(err("read the event counter"))?
        .unwrap_or(0);
    let first_mapped: i64 = tx
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM main.meta WHERE key = 'landed_seq'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(err("read the landed counter"))?
        .unwrap_or(0);
    for table in HISTORY {
        let columns: Vec<String> = tx
            .prepare("SELECT name FROM pragma_table_info(?1)")
            .and_then(|mut s| {
                s.query_map([table], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<String>>>()
            })
            .map_err(err("read the history columns"))?;
        let values: Vec<String> = columns
            .iter()
            .map(|c| {
                if *table == "events" && c == "seq" {
                    // After every stored number, in the new order.
                    format!("{first_seq} + row_number() OVER (ORDER BY seq)")
                } else if *table == "landed_commits" && c == "mapped_seq" {
                    // The same for when each commit was mapped (NEX-380).
                    format!("{first_mapped} + row_number() OVER (ORDER BY mapped_seq)")
                } else {
                    c.clone()
                }
            })
            .collect();
        tx.execute(
            &format!(
                "INSERT INTO main.{table} ({}) SELECT {} FROM fresh.{table} WHERE {}",
                columns.join(", "),
                values.join(", "),
                of_repo("fresh", table)
            ),
            [],
        )
        .map_err(err("store the new history"))?;
    }
    // What gic saw first wins, as in the upsert: the kept values, then the
    // new read's. The end and the conclusion go together (step 98's CHECK).
    tx.execute_batch(
        "UPDATE main.workflow_runs AS w SET
           first_started_ms = coalesce(k.first_started_ms, w.first_started_ms),
           first_ended_ms = CASE WHEN k.first_ended_ms IS NOT NULL THEN k.first_ended_ms
                                 ELSE w.first_ended_ms END,
           first_conclusion = CASE WHEN k.first_ended_ms IS NOT NULL THEN k.first_conclusion
                                   ELSE w.first_conclusion END
         FROM temp.kept_first AS k WHERE k.run_id = w.run_id;
         DROP TABLE temp.kept_first;",
    )
    .map_err(err("put back the first attempts"))?;
    // #987: what GitHub said of a push's PR when it was pushed. It does
    // not say that again once the PR is closed.
    for table in HISTORY_KEPT {
        tx.execute_batch(&format!(
            "INSERT INTO main.{table}
               SELECT * FROM temp.kept_{table}
               WHERE event_key IN (SELECT event_key FROM main.events)
               ON CONFLICT DO NOTHING;
             DROP TABLE temp.kept_{table};"
        ))
        .map_err(err("put back what was read of the events"))?;
    }
    tx.execute_batch("DROP TABLE temp.kept_events;")
        .map_err(err("drop the list of kept events"))?;
    tx.execute(
        "UPDATE main.meta SET value = CAST(
           max(CAST(value AS INTEGER), coalesce((SELECT max(seq) FROM main.events), 0)) AS TEXT)
         WHERE key = 'event_seq'",
        [],
    )
    .map_err(err("move the event counter"))?;
    tx.execute(
        "UPDATE main.meta SET value = CAST(
           max(CAST(value AS INTEGER),
               coalesce((SELECT max(mapped_seq) FROM main.landed_commits), 0)) AS TEXT)
         WHERE key = 'landed_seq'",
        [],
    )
    .map_err(err("move the landed counter"))?;
    tx.execute(
        "UPDATE main.meta SET value = lower(hex(randomblob(16))) WHERE key = 'cache_id'",
        [],
    )
    .map_err(err("renew the cache ID"))?;
    let count = |table: &str| -> Result<usize> {
        tx.query_row(
            &format!("SELECT count(*) FROM main.{table} WHERE repo_db_id = ?1"),
            [repo],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| usize::try_from(n).unwrap_or(0))
        .map_err(err("count the new history"))
    };
    let counts = (count("events")?, count("landed_commits")?);
    tx.commit().map_err(err("commit the swap"))?;
    Ok(counts)
}

/// Hold every section's next try until `until_ms` or later (NEX-52): a
/// rate limit binds the whole account, and other processes read this.
/// A later stored wait stays.
/// The outcome of a section's waiting-workflow read (NEX-104): why it
/// failed, or `None` after a good read. The stored counts stay either way.
pub(super) fn record_waiting_error(
    conn: &Connection,
    section_key: &str,
    error: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE sync_state SET waiting_error = ?2 WHERE scope = ?1",
        params![section_scope(section_key), error],
    )
    .map_err(|e| Error::cache("store the waiting-workflow error", e))?;
    Ok(())
}

/// Why the last read of the section's review request times failed
/// (NEX-261); `None`: it did not.
pub(super) fn record_asks_error(
    conn: &Connection,
    section_key: &str,
    error: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE sync_state SET asks_error = ?2 WHERE scope = ?1",
        params![section_scope(section_key), error],
    )
    .map_err(|e| Error::cache("store the review-request error", e))?;
    Ok(())
}

pub(super) fn hold_sections(conn: &Connection, section_key: &str, until_ms: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_state (scope, next_allowed_at_ms) VALUES (?1, ?2)
         ON CONFLICT (scope) DO NOTHING",
        params![section_scope(section_key), until_ms],
    )
    .map_err(|e| Error::cache("hold the section", e))?;
    conn.execute(
        "UPDATE sync_state SET next_allowed_at_ms = max(coalesce(next_allowed_at_ms, 0), ?1)
         WHERE scope LIKE 'section:%' OR scope LIKE 'issues:%'",
        [until_ms],
    )
    .map_err(|e| Error::cache("hold the sections", e))?;
    Ok(())
}

/// Hold the world sync and every section until `until_ms` or later
/// (NEX-183): a rate limit binds the whole account, as in
/// `hold_sections`. A later stored wait stays.
pub(super) fn hold_events(conn: &Connection, until_ms: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_state (scope, next_allowed_at_ms) VALUES ('events', ?1)
         ON CONFLICT (scope) DO UPDATE SET next_allowed_at_ms =
           max(coalesce(sync_state.next_allowed_at_ms, 0), excluded.next_allowed_at_ms)",
        [until_ms],
    )
    .map_err(|e| Error::cache("hold the event sync", e))?;
    conn.execute(
        "UPDATE sync_state SET next_allowed_at_ms = max(coalesce(next_allowed_at_ms, 0), ?1)
         WHERE scope LIKE 'section:%' OR scope LIKE 'issues:%'",
        [until_ms],
    )
    .map_err(|e| Error::cache("hold the sections", e))?;
    Ok(())
}

/// Whether the stored PR has the base branch and the base rules of `d`
/// (#634, review of #636): a retarget or a rule change can change
/// GitHub's `isRequired` while the check runs stay. A rule set that does
/// not parse is not the same.
fn same_base_and_rules(tx: &rusqlite::Transaction<'_>, d: &PrDetailRecord) -> Result<bool> {
    let repo = to_i64(d.pr.repo.db_id, "repo ID")?;
    let number = to_i64(d.pr.number, "PR number")?;
    let stored: Option<(Option<String>, Option<String>)> = tx
        .prepare_cached(
            "SELECT p.base_ref, s.merge_json
             FROM pull_requests p LEFT JOIN pr_detail_state s ON s.pr_pk = p.pk
             WHERE p.repo_db_id = ?1 AND p.number = ?2",
        )
        .and_then(|mut q| q.query_row(params![repo, number], |r| Ok((r.get(0)?, r.get(1)?))))
        .optional()
        .map_err(|e| Error::cache("read the stored base", e))?;
    let Some((base, merge)) = stored else {
        return Ok(false);
    };
    let rules = match merge {
        Some(json) => match serde_json::from_str::<crate::merge::MergeFacts>(&json) {
            Ok(f) => f.rules,
            Err(e) => {
                // The kind only: the JSON holds check names (host text).
                tracing::warn!("stored merge facts do not parse: {:?}", e.classify());
                return Ok(false);
            }
        },
        None => None,
    };
    let new_base = d.pr.details.as_ref().and_then(|x| x.base_ref.clone());
    let new_rules = d.merge.as_ref().and_then(|m| m.rules.clone());
    Ok(base == new_base && rules == new_rules)
}

/// A check's app ID as SQLite stores it (NEX-396).
fn app_id(c: &CheckRecord) -> Result<Option<i64>> {
    c.app_id.map(|id| to_i64(id, "app ID")).transpose()
}

/// Days a finished check run stays in `check_history` (NEX-263).
pub const CHECK_HISTORY_DAYS: i64 = 30;

/// The detail's finished check runs into `check_history` (NEX-263): a
/// run with a conclusion, a start and an end no earlier than its start,
/// for a known head. A status has no run to time. Rows of any repo
/// older than `CHECK_HISTORY_DAYS` (by their end) go, so a repo whose
/// PRs are not read again keeps none for long.
fn record_check_history(
    tx: &rusqlite::Transaction<'_>,
    d: &PrDetailRecord,
    head: Option<&str>,
    now_ms: i64,
) -> Result<()> {
    let repo = to_i64(d.pr.repo.db_id, "repo ID")?;
    let oldest = now_ms - CHECK_HISTORY_DAYS * 86_400_000;
    if let Some(head) = head.filter(|h| !h.is_empty()) {
        for c in &d.checks {
            let (CheckKind::Run, Some(conclusion), Some(start), Some(end)) = (
                c.kind,
                c.conclusion.as_deref(),
                c.started_at_ms,
                c.completed_at_ms,
            ) else {
                continue;
            };
            // One past the limit would go again below, at each refresh.
            if end < start || end < oldest || conclusion.is_empty() {
                continue;
            }
            execute_cached(
                tx,
                &CHECK_HISTORY_UPSERT,
                params![
                    repo,
                    c.key,
                    c.name,
                    c.workflow,
                    head,
                    conclusion,
                    start,
                    end,
                    app_id(c)?
                ],
            )
            .map_err(|e| Error::cache("store a check's history", e))?;
        }
    }
    execute_cached(
        tx,
        "DELETE FROM check_history WHERE completed_at_ms < ?1",
        params![oldest],
    )
    .map_err(|e| Error::cache("remove old check history", e))?;
    Ok(())
}

/// Store one PR detail fetch (NEX-26) in one transaction: the PR row (ordered
/// by fetch start, as in a section fetch), then its checks, reviews and
/// threads as a whole. A fetch that started before the stored one changes
/// only what the PR row rules allow, never the newer snapshot.
pub(super) fn record_pr_detail(
    conn: &mut Connection,
    host: &Host,
    started: i64,
    d: &PrDetailRecord,
    me: &str,
) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    // GitHub's `isRequired` depends on the base branch and its rules
    // (#634): a stored answer may stand for a read that did not ask only
    // while both are the same. Read them before this write changes them.
    let same_base = same_base_and_rules(&tx, d)?;
    let pk = upsert_pr(&tx, host, &d.pr, started)?.pk;
    let stored: Option<(i64, Option<String>, i64)> = tx
        .query_row(
            "SELECT fetched_at_ms, head_oid,
                    EXISTS (SELECT 1 FROM pr_checks WHERE pr_pk = ?1)
             FROM pr_detail_state WHERE pr_pk = ?1",
            [pk],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read detail state", e))?;
    // Checks only move forward (NEX-75): no checks for the head the stored
    // checks belong to keeps them, with the time they were seen.
    let new_head = d.pr.details.as_ref().and_then(|x| x.head_sha.clone());
    let keep_checks = d.checks.is_empty()
        && stored
            .as_ref()
            .is_some_and(|(_, head, any)| *any != 0 && head.is_some() && *head == new_head);
    let stored = stored.map(|(at, _, _)| at);
    // A finished run does not change: also an older fetch adds to the
    // history (NEX-263).
    record_check_history(&tx, d, new_head.as_deref(), started)?;
    if stored.is_some_and(|s| older(started, s)) {
        tx.commit().map_err(|e| Error::cache("commit write", e))?;
        return Ok(());
    }
    // The state the row shows with these checks ('' for none): the
    // preview names them while it shows that state.
    let ci_state: Option<String> = tx
        .query_row(
            "SELECT ci_state FROM pull_requests WHERE pk = ?1",
            [pk],
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("read the row's CI state", e))?;
    let reviews = serde_json::Value::Array(d.reviews.iter().map(review_json).collect());
    // A snapshot like the other parts: not asked stores NULL (unknown).
    let opinions = d.opinions.as_ref().map(|o| {
        serde_json::json!({
            "total": o.total,
            "reviews": o.reviews.iter().map(review_json).collect::<Vec<_>>(),
        })
        .to_string()
    });
    let conversation = d.conversation.as_ref().map(conversation_json);
    // NEX-372: `:next`'s rule over the words, for the cache's account.
    let asks = d
        .conversation
        .as_ref()
        .and_then(|c| crate::next::asks::digest(c, me))
        .map(|a| asks_json(&a));
    let life = d.life.as_ref().map(|l| {
        let mut v = serde_json::json!({
            "merged": l.merged_at_ms, "closed": l.closed_at_ms, "total": l.reviews_total,
            "reviews": l.reviews.iter().map(review_json).collect::<Vec<_>>(),
        });
        if let Some(j) = &l.journey {
            v["journey"] = journey_json(j);
        }
        v.to_string()
    });
    tx.execute(
        "INSERT INTO pr_detail_state (pr_pk, fetched_at_ms, checks_total, threads_total,
                                      requested_total, requested_json, reviews_json, head_oid,
                                      merge_known, merge_oid, checks_at_ms, events_known,
                                      merge_json, pr_updated_at_ms, stack_json, opinions_json,
                                      conversation_json, life_json, ci_state, base_oid,
                                      asks_json, pending_review_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, ?2, 1, ?11, ?12, ?13, ?14, ?15, ?16,
                 ?17, ?18, ?19, ?20)
         ON CONFLICT (pr_pk) DO UPDATE SET
           fetched_at_ms = excluded.fetched_at_ms,
           pr_updated_at_ms = excluded.pr_updated_at_ms,
           stack_json = excluded.stack_json,
           opinions_json = excluded.opinions_json,
           conversation_json = excluded.conversation_json,
           asks_json = excluded.asks_json,
           pending_review_json = excluded.pending_review_json,
           life_json = excluded.life_json,
           checks_total = CASE WHEN ?10 THEN checks_total ELSE excluded.checks_total END,
           checks_at_ms = CASE WHEN ?10 THEN coalesce(checks_at_ms, fetched_at_ms)
                               ELSE excluded.checks_at_ms END,
           events_known = CASE WHEN ?10 THEN events_known ELSE 1 END,
           ci_state = CASE WHEN ?10 THEN ci_state ELSE excluded.ci_state END,
           merge_json = excluded.merge_json,
           threads_total = excluded.threads_total, requested_total = excluded.requested_total,
           requested_json = excluded.requested_json, reviews_json = excluded.reviews_json,
           head_oid = excluded.head_oid, base_oid = excluded.base_oid,
           merge_known = 1, merge_oid = excluded.merge_oid",
        params![
            pk,
            started,
            to_i64(d.checks_total, "check total")?,
            to_i64(d.threads_total, "thread total")?,
            to_i64(d.requested_total, "request total")?,
            serde_json::to_string(&d.requested_reviewers).expect("strings serialize"),
            reviews.to_string(),
            // The head these checks belong to (NEX-53).
            d.pr.details.as_ref().and_then(|x| x.head_sha.clone()),
            d.merge_oid,
            keep_checks,
            d.merge
                .as_ref()
                .map(|m| serde_json::to_string(m).expect("merge facts serialize")),
            // The version of the PR this detail is of (NEX-94).
            d.pr.updated_at_ms,
            d.stack_layers.as_ref().map(layers_json),
            opinions,
            conversation,
            life,
            ci_state.unwrap_or_default(),
            // The base these commits follow (NEX-382).
            d.base_oid,
            asks,
            // #676: not asked stores NULL (not known), never "none".
            d.pending_review.as_ref().map(pending_review_json),
        ],
    )
    .map_err(|e| Error::cache("record detail state", e))?;

    // A read that did not ask GitHub's `isRequired` (a batch) keeps the
    // stored answer of the same check (#634): "not asked" is not "no".
    // Only for the same base and rules: else the rules decide.
    let mut asked: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
    if !keep_checks {
        if same_base && d.checks.iter().any(|c| c.is_required.is_none()) {
            let mut q = tx
                .prepare_cached(
                    "SELECT check_key, is_required FROM pr_checks
                     WHERE pr_pk = ?1 AND is_required IS NOT NULL",
                )
                .map_err(|e| Error::cache("read checks' required state", e))?;
            asked = q
                .query_map([pk], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))
                .and_then(Iterator::collect)
                .map_err(|e| Error::cache("read checks' required state", e))?;
        }
        // The stored set is exactly what the read returned. A check that
        // did not change is not written (#987), as threads below (#418).
        let mut keys = std::collections::HashSet::new();
        if !d.checks.iter().all(|c| keys.insert(c.key.as_str())) {
            return Err(Error::Internal("a PR detail names a check twice".into()));
        }
        let keys = serde_json::to_string(&keys).expect("strings serialize");
        execute_cached(
            &tx,
            "DELETE FROM pr_checks
             WHERE pr_pk = ?1 AND check_key NOT IN (SELECT value FROM json_each(?2))",
            params![pk, keys],
        )
        .map_err(|e| Error::cache("drop gone checks", e))?;
    }
    for c in &d.checks {
        execute_cached(
            &tx,
            &CHECK_UPSERT,
            params![
                pk,
                c.key,
                match c.kind {
                    CheckKind::Run => "run",
                    CheckKind::Status => "status",
                },
                c.name,
                c.workflow,
                c.status,
                c.conclusion,
                c.started_at_ms,
                c.completed_at_ms,
                c.url,
                c.event,
                c.attempt,
                c.description,
                app_id(c)?,
                c.is_required.or_else(|| asked.get(&c.key).copied()),
            ],
        )
        .map_err(|e| Error::cache("store a check", e))?;
    }
    if let Some(x) = &d.pr.details
        && let Some(head) = &x.head_sha
        && let Some(waiting) = d.waiting
    {
        let read = crate::provider::Waiting {
            node_id: d.pr.node_id.clone(),
            head_sha: head.clone(),
            ci_state: x.ci_state,
            ci_known: x.ci_known,
            waiting,
        };
        record_waiting(&tx, pk, started, &read)?;
    }

    // Threads and comments are kept by their host IDs (#418): a row the
    // read returns unchanged is not written, so the comment search indexes
    // change only for bodies that changed. The stored set is still exactly
    // what the read returned (#411); comments go with their threads (ON
    // DELETE CASCADE).
    // A read names each thread and comment once: one that names one twice
    // is not stored (an upsert would quietly keep the last).
    let mut seen_threads = std::collections::HashSet::new();
    let mut seen_comments = std::collections::HashSet::new();
    for t in &d.threads {
        if !seen_threads.insert(t.node_id.as_str())
            || !t.comments.iter().all(|c| seen_comments.insert(c.db_id))
        {
            return Err(Error::Internal(
                "a PR detail names a review thread or comment twice".into(),
            ));
        }
    }
    let threads = serde_json::to_string(&d.threads.iter().map(|t| &t.node_id).collect::<Vec<_>>())
        .expect("strings serialize");
    tx.execute(
        "DELETE FROM review_threads
         WHERE pr_pk = ?1 AND thread_node_id NOT IN (SELECT value FROM json_each(?2))",
        params![pk, threads],
    )
    .map_err(|e| Error::cache("drop gone threads", e))?;
    for t in &d.threads {
        // NEX-33: not asked stays apart from "GitHub named none".
        let commit = d.thread_commits.get(&t.node_id);
        execute_cached(
            &tx,
            &THREAD_UPSERT,
            params![
                t.node_id,
                pk,
                t.path,
                t.line.map(|v| to_i64(v, "line")).transpose()?,
                t.original_line.map(|v| to_i64(v, "line")).transpose()?,
                t.start_line.map(|v| to_i64(v, "line")).transpose()?,
                t.diff_side,
                t.is_resolved,
                t.is_outdated,
                to_i64(t.comments_total, "comment total")?,
                t.viewer_can_resolve,
                t.viewer_can_unresolve,
                commit.is_some(),
                commit.cloned().flatten(),
            ],
        )
        .map_err(|e| Error::cache("store thread", e))?;
        let comments = t
            .comments
            .iter()
            .map(|c| to_i64(c.db_id, "comment ID"))
            .collect::<Result<Vec<_>>>()?;
        execute_cached(
            &tx,
            "DELETE FROM review_comments
             WHERE thread_node_id = ?1 AND comment_db_id NOT IN (SELECT value FROM json_each(?2))",
            params![
                t.node_id,
                serde_json::to_string(&comments).expect("numbers serialize")
            ],
        )
        .map_err(|e| Error::cache("drop gone comments", e))?;
        for (c, id) in t.comments.iter().zip(comments) {
            // The body's update trigger re-indexes only a changed body.
            execute_cached(
                &tx,
                &COMMENT_UPSERT,
                params![
                    id,
                    t.node_id,
                    c.author_login,
                    kind_param(c.author_login.as_deref(), c.author_kind),
                    c.body,
                    c.created_at_ms,
                    c.diff_hunk,
                    c.author_association,
                    c.state,
                    c.minimized,
                    c.minimized_reason
                        .as_ref()
                        .filter(|_| c.minimized == Some(true)),
                    c.published_at_ms,
                ],
            )
            .map_err(|e| Error::cache("store comment", e))?;
        }
    }
    // A commit's message never changes. Only a complete list proves that
    // a commit is gone (a force push); a partial list keeps cached messages.
    // The search indexes change only for what changed (NEX-32).
    if let Some(c) = &d.commits {
        if c.messages.len() as u64 == c.total {
            let oids =
                serde_json::to_string(&c.messages.iter().map(|m| &m.oid).collect::<Vec<_>>())
                    .expect("strings serialize");
            tx.execute(
                "DELETE FROM pr_commits
                 WHERE pr_pk = ?1 AND oid NOT IN (SELECT value FROM json_each(?2))",
                params![pk, oids],
            )
            .map_err(|e| Error::cache("drop gone commits", e))?;
        }
        for m in &c.messages {
            execute_cached(
                &tx,
                "INSERT INTO pr_commits (pr_pk, oid, message) VALUES (?1, ?2, ?3)
                 ON CONFLICT (pr_pk, oid) DO NOTHING",
                params![pk, m.oid, m.message],
            )
            .map_err(|e| Error::cache("store commit message", e))?;
        }
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(())
}

/// Claim the next automatic sync of a section until `until_ms`. Only one
/// process wins a slot: the check and the write are one statement. `force`
/// (the user pressed `r`) takes the slot even if another process holds it.
/// A crashed holder needs no cleanup: its claim simply runs out.
pub(super) fn claim_sync(
    conn: &Connection,
    section_key: &str,
    now_ms: i64,
    until_ms: i64,
    force: bool,
) -> Result<bool> {
    claim_scope(conn, &section_scope(section_key), now_ms, until_ms, force)
}

/// The claim of `claim_sync` for any scope of `sync_state`.
pub(super) fn claim_scope(
    conn: &Connection,
    scope: &str,
    now_ms: i64,
    until_ms: i64,
    force: bool,
) -> Result<bool> {
    let changed = conn
        .execute(
            "INSERT INTO sync_state (scope, next_due_at_ms) VALUES (?1, ?3)
             ON CONFLICT (scope) DO UPDATE SET next_due_at_ms = excluded.next_due_at_ms
             WHERE ?4 OR coalesce(sync_state.next_due_at_ms, 0) <= ?2
                OR sync_state.next_due_at_ms > ?2 + ?5",
            params![scope, now_ms, until_ms, force, CLOCK_STEP_MS],
        )
        .map_err(|e| Error::cache("claim sync", e))?;
    Ok(changed > 0)
}

/// Give back a claim this process made and did not use (NEX-96): it quit
/// while the sync ran. Only if the claim is still the one it wrote: a
/// newer claim, by another process or by `r`, stays.
pub(super) fn release_scope(conn: &Connection, scope: &str, until_ms: i64) -> Result<()> {
    conn.execute(
        "UPDATE sync_state SET next_due_at_ms = NULL
         WHERE scope = ?1 AND next_due_at_ms = ?2",
        params![scope, until_ms],
    )
    .map_err(|e| Error::cache("give back the sync claim", e))?;
    Ok(())
}

/// Move a claim this process made until `until_ms` to `at_ms` (NEX-162),
/// only if it is still the one it wrote. Returns whether it moved.
pub(super) fn move_scope(
    conn: &Connection,
    scope: &str,
    until_ms: i64,
    at_ms: i64,
) -> Result<bool> {
    let changed = conn
        .execute(
            "UPDATE sync_state SET next_due_at_ms = ?3
             WHERE scope = ?1 AND next_due_at_ms = ?2",
            params![scope, until_ms, at_ms],
        )
        .map_err(|e| Error::cache("move the sync claim", e))?;
    Ok(changed > 0)
}

pub(super) fn section_scope(section_key: &str) -> String {
    format!("section:{section_key}")
}

// A stored time `time::CLOCK_STEP_MS` after a fetch's start means the
// clock stepped back: the fetch, which runs now, is the newer news, and
// the stored order is not trusted (NEX-91).
use crate::time::CLOCK_STEP_MS;

pub(super) fn clock_stepped(started: i64, stored: i64) -> bool {
    stored - started > CLOCK_STEP_MS
}

/// Whether a fetch that started at `started` is older news than what was
/// stored at `stored`.
pub(super) fn older(started: i64, stored: i64) -> bool {
    started < stored && !clock_stepped(started, stored)
}

enum Change {
    Inserted,
    Updated,
    SkippedOlder,
}

struct Outcome {
    pk: i64,
    change: Change,
}

// A page and its final result share a start time. Compare assigned values
// too, so completion skips repeated writes while changed facts at the same
// time still store. A new read time skips the value comparison. Keep each
// UPDATE's comparison with its SET values.
fn upsert_pr(tx: &Connection, host: &Host, pr: &PrRecord, started: i64) -> Result<Outcome> {
    let repo_id = to_i64(pr.repo.db_id, "repo ID")?;
    let number = to_i64(pr.number, "PR number")?;
    // No repo name: the log prints cache errors whole, and a name can be
    // private (NEX-238).
    let what = || format!("PR #{} of repo {} on {host}", pr.number, pr.repo.db_id);

    execute_cached(
        tx,
        "INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (repo_db_id) DO UPDATE SET
           node_id = excluded.node_id, full_name = excluded.full_name,
           is_private = excluded.is_private, fetched_at_ms = excluded.fetched_at_ms
         WHERE (excluded.fetched_at_ms >= repos.fetched_at_ms
                OR repos.fetched_at_ms > excluded.fetched_at_ms + ?6)
           AND (repos.fetched_at_ms IS NOT excluded.fetched_at_ms
                OR (repos.node_id, repos.full_name, repos.is_private)
                   IS NOT (excluded.node_id, excluded.full_name, excluded.is_private))",
        params![
            repo_id,
            pr.repo.node_id,
            pr.repo.full_name,
            pr.repo.is_private,
            started,
            CLOCK_STEP_MS
        ],
    )
    .map_err(|e| Error::cache(format!("store repo of {}", what()), e))?;
    execute_cached(
        tx,
        "INSERT INTO repo_names (full_name, repo_db_id, first_seen_ms, last_seen_ms)
         VALUES (?1, ?2, ?3, ?3)
         ON CONFLICT (full_name, repo_db_id) DO UPDATE SET
           first_seen_ms = min(first_seen_ms, excluded.first_seen_ms),
           last_seen_ms = max(last_seen_ms, excluded.last_seen_ms)
         WHERE excluded.first_seen_ms < first_seen_ms
            OR excluded.last_seen_ms > last_seen_ms",
        params![pr.repo.full_name, repo_id, started],
    )
    .map_err(|e| Error::cache(format!("store repo name of {}", what()), e))?;

    // The stable key is (repo, number); the node ID is data (NEX-25).
    // The last column: the same head with the same review decision.
    let (review, _, sha, _) = details_params(pr.details.as_ref(), started);
    let review_known = pr.details.as_ref().is_none_or(|d| d.review_known);
    let existing: Option<(i64, i64, i64, Option<i64>, bool, bool)> = tx
        .prepare_cached(
            "SELECT pk, updated_at_ms, fetched_at_ms, detail_fetched_at_ms, title IS NOT ?3,
                    head_sha IS ?4 AND review_decision IS ?5 AND review_known IS ?6
             FROM pull_requests WHERE repo_db_id = ?1 AND number = ?2",
        )
        .and_then(|mut s| {
            s.query_row(
                params![repo_id, number, pr.title, sha, review, review_known],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
        })
        .optional()
        .map_err(|e| Error::cache(format!("look up {}", what()), e))?;

    let labels = labels_json(&pr.labels);
    let comments = to_i64(pr.comments_count, "comment count")?;

    let mut opinions = opinion_params(pr.details.as_ref())?;
    let Some((pk, stored_updated, stored_fetched, stored_detail, retitled, same_review)) = existing
    else {
        let (review, ci, sha, detail_at) = details_params(pr.details.as_ref(), started);
        let (known, mine, mine_at) = my_review_params(pr.details.as_ref());
        execute_cached(
            tx,
            "INSERT INTO pull_requests (
               repo_db_id, number, node_id, title, author_login, author_kind,
               state, is_draft, labels_json, comments_count, created_at_ms, updated_at_ms,
               host_updated_at, fetched_at_ms, review_decision, ci_state, head_sha,
               detail_fetched_at_ms, my_review_known, my_review_oid, my_review_at_ms,
               base_ref, ci_known, ci_at_ms, head_at_ms, review_known, approvals,
               changes_requested, head_ref, bot_approvals, bot_changes_requested,
               labels_whole, author_association)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                     ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?18, ?24, ?25, ?26, ?27,
                     ?28, ?29, ?30, ?31, ?32)",
            params![
                repo_id,
                number,
                pr.node_id,
                pr.title,
                pr.author_login,
                kind_param(pr.author_login.as_deref(), pr.author_kind),
                pr.state.as_str(),
                pr.is_draft,
                labels,
                comments,
                pr.created_at_ms,
                pr.updated_at_ms,
                pr.host_updated_at,
                started,
                review,
                ci,
                sha,
                detail_at,
                known,
                mine,
                mine_at,
                pr.details.as_ref().and_then(|d| d.base_ref.as_deref()),
                pr.details.as_ref().is_none_or(|d| d.ci_known),
                pr.details.as_ref().and_then(|d| d.head_at_ms),
                pr.details.as_ref().is_none_or(|d| d.review_known),
                opinions.1,
                opinions.2,
                pr.details.as_ref().and_then(|d| d.head_ref.as_deref()),
                opinions.3,
                opinions.4,
                pr.labels_known && pr.labels_whole,
                pr.author_association,
            ],
        )
        .map_err(|e| Error::cache(format!("insert {}", what()), e))?;
        let pk = tx.last_insert_rowid();
        // A body the answer did not give is not stored (#931): no row
        // reads as empty until a read gives it.
        if pr.body_known {
            record_body(tx, pk, &pr.body)
                .map_err(|e| Error::cache(format!("store body of {}", what()), e))?;
        }
        record_stack(tx, pk, pr.details.as_ref())?;
        record_size(tx, pk, pr.details.as_ref(), started)?;
        record_auto_merge(tx, pk, pr.details.as_ref(), started)?;
        record_read(tx, pk, pr.details.as_ref(), started)?;
        return Ok(Outcome {
            pk,
            change: Change::Inserted,
        });
    };

    // PR fields: newer `updatedAt` wins; on a tie, the later-started fetch.
    let fields_newer = pr.updated_at_ms > stored_updated
        || (pr.updated_at_ms == stored_updated && started >= stored_fetched);
    if fields_newer {
        // A new title writes the body's search terms again (`pr_au`). A
        // body that changes too goes first, so its old terms are not
        // written one more time (NEX-309). A body the answer did not
        // give stays (#931).
        if retitled && pr.body_known {
            execute_cached(
                tx,
                "DELETE FROM pr_bodies WHERE pr_pk = ?1 AND body IS NOT ?2",
                params![pk, pr.body],
            )
            .map_err(|e| Error::cache(format!("replace body of {}", what()), e))?;
        }
        execute_cached(
            tx,
            // The state also moves by itself (#661, `state_read_ms`): a
            // fetch that started before that read keeps it, and GitHub
            // never opens or closes a merged PR.
            "UPDATE pull_requests SET
               node_id = ?2, title = ?3, author_login = ?4, author_kind = ?5,
               state = CASE WHEN ?6 = 'merged' OR state = 'merged' THEN 'merged'
                                       WHEN state_read_ms > ?13
                                         AND state_read_ms <= ?13 + ?14 THEN state
                                       ELSE ?6 END,
               state_fetched = nullif(?6, CASE WHEN ?6 = 'merged' OR state = 'merged' THEN 'merged'
                                       WHEN state_read_ms > ?13
                                         AND state_read_ms <= ?13 + ?14 THEN state
                                       ELSE ?6 END),
               is_draft = ?7, labels_json = coalesce(?8, labels_json),
               labels_whole = ?15, author_association = ?16,
               comments_count = ?9,
               created_at_ms = ?10, updated_at_ms = ?11, host_updated_at = ?12,
               fetched_at_ms = ?13
             WHERE pk = ?1
               AND (fetched_at_ms IS NOT ?13
                    OR (node_id, title, author_login, author_kind, state,
                        is_draft, labels_json, labels_whole, author_association,
                        comments_count, created_at_ms,
                        updated_at_ms, host_updated_at, state_fetched)
                       IS NOT (?2, ?3, ?4, ?5,
                          CASE WHEN ?6 = 'merged' OR state = 'merged' THEN 'merged'
                               WHEN state_read_ms > ?13
                                 AND state_read_ms <= ?13 + ?14 THEN state
                               ELSE ?6 END,
                          ?7, coalesce(?8, labels_json), ?15, ?16,
                          ?9, ?10, ?11, ?12,
                          nullif(?6, CASE WHEN ?6 = 'merged' OR state = 'merged' THEN 'merged'
                                       WHEN state_read_ms > ?13
                                         AND state_read_ms <= ?13 + ?14 THEN state
                                       ELSE ?6 END)))",
            params![
                pk,
                pr.node_id,
                pr.title,
                pr.author_login,
                kind_param(pr.author_login.as_deref(), pr.author_kind),
                pr.state.as_str(),
                pr.is_draft,
                // No label list keeps the stored labels (#931). A list
                // that is not whole replaces them: it is newer, and a
                // label it gives is on the PR.
                pr.labels_known.then_some(labels.as_str()),
                comments,
                pr.created_at_ms,
                pr.updated_at_ms,
                pr.host_updated_at,
                started,
                CLOCK_STEP_MS,
                // Stored labels that a newer read did not give again are
                // not known whole any more: the row's age moves on.
                pr.labels_known && pr.labels_whole,
                pr.author_association,
            ],
        )
        .map_err(|e| Error::cache(format!("update {}", what()), e))?;
        if pr.body_known {
            record_body(tx, pk, &pr.body)
                .map_err(|e| Error::cache(format!("store body of {}", what()), e))?;
        }
    }

    // An answer that cannot say the counts keeps the stored ones while the
    // PR did not move since they were read (#987): the list asks for 20
    // opinions, the detail for 100. Only with a decision from GitHub: with
    // none, the counts alone say "approved" (NEX-168), and that a
    // dismissed review moves `updatedAt` is not known.
    let same_review = same_review && review.is_some() && pr.updated_at_ms == stored_updated;
    if opinions.1.is_none() && same_review {
        opinions.0 = false;
    }
    // Details: ordered by fetch start only; `updatedAt` does not move for CI.
    let details_newer = stored_detail.is_none_or(|at| !older(started, at));
    if pr.details.is_some() && details_newer {
        let (review, ci, sha, detail_at) = details_params(pr.details.as_ref(), started);
        let (known, mine, mine_at) = my_review_params(pr.details.as_ref());
        execute_cached(
            tx,
            // A fetch that did not ask for the viewer's review or the base
            // keeps what is stored: not asked is not "none" (NEX-53).
            // CI only moves forward (NEX-75): an answer that says no
            // checks, or nothing, for the head a stored state belongs to
            // keeps that state and the time it was seen. From 2026-10-01
            // the host deletes old CI history; it never un-runs a check.
            // (SET reads the row as it was before this update.)
            "UPDATE pull_requests SET review_decision = ?2, review_known = ?12,
               ci_state = CASE WHEN ?3 IS NULL AND ci_state IS NOT NULL AND head_sha IS ?4
                               THEN ci_state ELSE ?3 END,
               ci_at_ms = CASE WHEN ?3 IS NULL AND ci_state IS NOT NULL AND head_sha IS ?4
                               THEN coalesce(ci_at_ms, detail_fetched_at_ms) ELSE ?5 END,
               ci_known = CASE WHEN ?3 IS NULL AND ci_state IS NOT NULL AND head_sha IS ?4
                               THEN 1 ELSE ?10 END,
               head_at_ms = CASE WHEN head_sha IS ?4 THEN coalesce(?11, head_at_ms) ELSE ?11 END,
               head_sha = ?4,
               detail_fetched_at_ms = ?5,
               my_review_oid = CASE WHEN ?6 THEN ?7 ELSE my_review_oid END,
               my_review_at_ms = CASE WHEN ?6 THEN ?8 ELSE my_review_at_ms END,
               my_review_known = CASE WHEN ?6 THEN ?6 ELSE my_review_known END,
               base_ref = coalesce(?9, base_ref),
               head_ref = coalesce(?16, head_ref),
               approvals = CASE WHEN ?13 THEN ?14 ELSE approvals END,
               changes_requested = CASE WHEN ?13 THEN ?15 ELSE changes_requested END,
               bot_approvals = CASE WHEN ?13 THEN ?17 ELSE bot_approvals END,
               bot_changes_requested = CASE WHEN ?13 THEN ?18 ELSE bot_changes_requested END
             WHERE pk = ?1
               AND (detail_fetched_at_ms IS NOT ?5
                    OR (review_decision, review_known, ci_state, ci_at_ms,
                        ci_known, head_at_ms, head_sha, my_review_oid,
                        my_review_at_ms, my_review_known, base_ref, head_ref,
                        approvals, changes_requested, bot_approvals,
                        bot_changes_requested)
                       IS NOT (?2,
                           ?12,
                           CASE WHEN ?3 IS NULL AND ci_state IS NOT NULL AND head_sha IS ?4
                               THEN ci_state ELSE ?3 END,
                           CASE WHEN ?3 IS NULL AND ci_state IS NOT NULL AND head_sha IS ?4
                               THEN coalesce(ci_at_ms, detail_fetched_at_ms) ELSE ?5 END,
                           CASE WHEN ?3 IS NULL AND ci_state IS NOT NULL AND head_sha IS ?4
                               THEN 1 ELSE ?10 END,
                           CASE WHEN head_sha IS ?4 THEN coalesce(?11, head_at_ms) ELSE ?11 END,
                           ?4,
                           CASE WHEN ?6 THEN ?7 ELSE my_review_oid END,
                           CASE WHEN ?6 THEN ?8 ELSE my_review_at_ms END,
                           CASE WHEN ?6 THEN ?6 ELSE my_review_known END,
                           coalesce(?9, base_ref),
                           coalesce(?16, head_ref),
                           CASE WHEN ?13 THEN ?14 ELSE approvals END,
                           CASE WHEN ?13 THEN ?15 ELSE changes_requested END,
                           CASE WHEN ?13 THEN ?17 ELSE bot_approvals END,
                           CASE WHEN ?13 THEN ?18 ELSE bot_changes_requested END))",
            params![
                pk,
                review,
                ci,
                sha,
                detail_at,
                known,
                mine,
                mine_at,
                pr.details.as_ref().and_then(|d| d.base_ref.as_deref()),
                pr.details.as_ref().is_none_or(|d| d.ci_known),
                pr.details.as_ref().and_then(|d| d.head_at_ms),
                pr.details.as_ref().is_none_or(|d| d.review_known),
                opinions.0,
                opinions.1,
                opinions.2,
                pr.details.as_ref().and_then(|d| d.head_ref.as_deref()),
                opinions.3,
                opinions.4,
            ],
        )
        .map_err(|e| Error::cache(format!("update details of {}", what()), e))?;
        record_stack(tx, pk, pr.details.as_ref())?;
        record_size(tx, pk, pr.details.as_ref(), started)?;
        record_auto_merge(tx, pk, pr.details.as_ref(), started)?;
    }
    // Not with the other details: a detail fetch that does not ask for it
    // must not make a list fetch that started a moment before older news.
    record_read(tx, pk, pr.details.as_ref(), started)?;

    Ok(Outcome {
        pk,
        change: if fields_newer {
            Change::Updated
        } else {
            Change::SkippedOlder
        },
    })
}

/// One review as `reviews_json` and `opinions_json` store it. `body` is
/// left out when not asked.
fn review_json(r: &ReviewRecord) -> serde_json::Value {
    let mut v = serde_json::json!({
        "author": r.author_login, "kind": kind_param(r.author_login.as_deref(), r.author_kind),
        "state": r.state, "at": r.submitted_at_ms,
    });
    if let Some(tie) = &r.author_association {
        v["tie"] = tie.as_str().into();
    }
    if let Some(body) = &r.body {
        v["body"] = body.as_str().into();
    }
    // Missing: not asked; `null`: GitHub names no commit (#672).
    // A word that is no commit ID stays not known.
    if let Some(commit) = r
        .commit
        .as_ref()
        .filter(|c| c.as_deref().is_none_or(crate::xray::compare::is_oid))
    {
        v["commit"] = commit.as_deref().into();
    }
    v
}

/// A PR's journey facts as `life_json.journey` stores them (NEX-384).
fn journey_json(j: &crate::life::JourneyFacts) -> serde_json::Value {
    use crate::life::ItemKind;
    let items: Vec<serde_json::Value> = j
        .items
        .iter()
        .map(|i| {
            let (kind, reason) = match &i.kind {
                ItemKind::Ready => ("ready", None),
                ItemKind::Draft => ("draft", None),
                ItemKind::Queued => ("queued", None),
                ItemKind::Unqueued { reason } => ("unqueued", reason.as_deref()),
                ItemKind::Dismissed { previous, review } => {
                    return serde_json::json!({
                        "kind": "dismissed", "at": i.at_ms, "previous": previous,
                        "review": review.as_ref().map(review_json),
                    });
                }
            };
            serde_json::json!({ "kind": kind, "at": i.at_ms, "reason": reason })
        })
        .collect();
    serde_json::json!({
        "draft": j.draft, "total": j.items_total, "items": items,
        "approvals_total": j.approvals_total,
        "approvals": j.approvals.iter().map(review_json).collect::<Vec<_>>(),
        "merged_by": j.merged_by.as_ref().map(|a| serde_json::json!({
            "login": a.login, "kind": kind_param(Some(&a.login), a.kind),
        })),
    })
}

/// `:next`'s digest as `pr_detail_state.asks_json` stores it (NEX-372).
fn asks_json(a: &crate::next::asks::Digest) -> String {
    use crate::next::asks::AskState;
    let mut v = serde_json::json!({ "me": a.me });
    match &a.state {
        AskState::Asked(x) => {
            v["state"] = "asked".into();
            v["first"] = x.first_ms.into();
            v["newest"] = x.newest_ms.into();
            v["by"] =
                x.by.iter()
                    .map(|(login, kind)| {
                        serde_json::json!({
                            "author": login, "kind": kind_param(login.as_deref(), *kind),
                        })
                    })
                    .collect();
        }
        AskState::No => v["state"] = "no".into(),
        AskState::NotKnown => v["state"] = "cut".into(),
    }
    v.to_string()
}

/// The viewer's unsent review as `pr_detail_state.pending_review_json`
/// stores it (#676): `[]` for none, else one `{id, comments, created,
/// updated}`.
fn pending_review_json(p: &Option<PendingReviewRecord>) -> String {
    let list: Vec<serde_json::Value> = p
        .iter()
        .map(|p| {
            serde_json::json!({
                "id": p.id, "comments": p.comments,
                "created": p.created_at_ms, "updated": p.updated_at_ms,
            })
        })
        .collect();
    serde_json::Value::Array(list).to_string()
}

/// A conversation as `pr_detail_state.conversation_json` stores it.
fn conversation_json(c: &Conversation) -> String {
    let comments: Vec<serde_json::Value> = c
        .comments
        .iter()
        .map(|c| {
            serde_json::json!({
                "id": c.db_id, "author": c.author_login,
                "kind": kind_param(c.author_login.as_deref(), c.author_kind),
                "body": c.body, "at": c.created_at_ms, "minimized": c.minimized,
                "reason": c.minimized_reason, "tie": c.author_association,
            })
        })
        .collect();
    let mut out = serde_json::json!({ "total": c.total, "comments": comments });
    // NEX-372: no key when not asked, so an older read stays "not asked".
    if let Some(r) = &c.reviews {
        let items: Vec<serde_json::Value> = r
            .reviews
            .iter()
            .map(|w| {
                serde_json::json!({
                    "author": w.author_login,
                    "kind": kind_param(w.author_login.as_deref(), w.author_kind),
                    "state": w.state, "body": w.body, "at": w.submitted_at_ms,
                    "minimized": w.minimized,
                })
            })
            .collect();
        out["reviews"] = serde_json::json!({ "total": r.total, "items": items });
    }
    out.to_string()
}

/// A stack's layers as `pr_detail_state.stack_json` stores them.
fn layers_json(l: &crate::stack::Layers) -> String {
    let layers: Vec<serde_json::Value> = l
        .layers
        .iter()
        .map(|x| {
            serde_json::json!({
                "position": x.position, "number": x.number,
                "state": x.state.as_str(), "draft": x.draft,
            })
        })
        .collect();
    serde_json::json!({ "number": l.number, "size": l.size, "layers": layers }).to_string()
}

/// A PR's place in its stack (NEX-39), with the other details: adding a
/// PR to a stack does not move its `updatedAt`. Not asked keeps what is
/// stored.
fn record_stack(tx: &Connection, pk: i64, details: Option<&PrDetails>) -> Result<()> {
    let Some(stack) = details.and_then(|d| d.stack.as_ref()) else {
        return Ok(());
    };
    let place = stack.as_ref();
    execute_cached(
        tx,
        "UPDATE pull_requests SET stack_known = 1, stack_number = ?2, stack_size = ?3,
                                  stack_position = ?4, stack_base = ?5
         WHERE pk = ?1
               AND (stack_known, stack_number, stack_size, stack_position, stack_base)
                   IS NOT (1, ?2, ?3, ?4, ?5)",
        params![
            pk,
            place
                .map(|p| to_i64(p.number, "stack number"))
                .transpose()?,
            place.map(|p| to_i64(p.size, "stack size")).transpose()?,
            place
                .map(|p| to_i64(p.position, "stack position"))
                .transpose()?,
            place.map(|p| p.base_ref.as_str()),
        ],
    )
    .map_err(|e| Error::cache("store the stack", e))?;
    Ok(())
}

/// Whether the viewer has read the PR (NEX-119), by the start of the
/// fetches that asked for it: reading a PR does not move its `updatedAt`,
/// and the PR view's detail fetch does not ask. Not asked keeps what is
/// stored.
/// The PR's size and GitHub's `mergeable` (NEX-160), with the other
/// details, so the newest fetch start wins. Each part keeps the head it
/// was read for: a read shows it only while that is the row's head. Not
/// asked keeps what is stored; the answer could not say stores NULL.
fn record_size(tx: &Connection, pk: i64, details: Option<&PrDetails>, started: i64) -> Result<()> {
    let Some(d) = details else {
        return Ok(());
    };
    if let Some(size) = d.size {
        let n = |v: u64, what: &str| to_i64(v, what);
        execute_cached(
            tx,
            "UPDATE pull_requests SET additions = ?2, deletions = ?3, changed_files = ?4,
                                      size_head = ?5, size_at_ms = ?6
             WHERE pk = ?1
               AND (size_at_ms IS NOT ?6
                    OR (additions, deletions, changed_files, size_head)
                       IS NOT (?2, ?3, ?4, ?5))",
            params![
                pk,
                size.map(|s| n(s.additions, "additions")).transpose()?,
                size.map(|s| n(s.deletions, "deletions")).transpose()?,
                size.map(|s| n(s.changed_files, "changed files"))
                    .transpose()?,
                d.head_sha,
                started,
            ],
        )
        .map_err(|e| Error::cache("store the PR's size", e))?;
    }
    if let Some(mergeable) = d.mergeable {
        execute_cached(
            tx,
            "UPDATE pull_requests SET mergeable = ?2, mergeable_head = ?3, mergeable_at_ms = ?4
             WHERE pk = ?1
               AND (mergeable_at_ms IS NOT ?4
                    OR (mergeable, mergeable_head) IS NOT (?2, ?3))",
            params![
                pk,
                mergeable.map(gic_proto::Mergeable::as_str),
                d.head_sha,
                started
            ],
        )
        .map_err(|e| Error::cache("store whether the PR merges", e))?;
    }
    Ok(())
}

/// Whether auto-merge is on (#928), with the other details: the list
/// and the detail both ask, so the newest read that asked wins, and an
/// older one never replaces it (`upsert_pr` writes details only when not
/// older). It keeps the head it was read for and the start of its read:
/// a read shows it only while that is the row's head. Not asked keeps
/// what is stored.
fn record_auto_merge(
    tx: &Connection,
    pk: i64,
    details: Option<&PrDetails>,
    started: i64,
) -> Result<()> {
    use crate::merge::AutoMerge;
    let Some(d) = details else {
        return Ok(());
    };
    let (word, enabled_at_ms) = match d.auto_merge {
        None | Some(AutoMerge::NotKnown) => return Ok(()),
        Some(AutoMerge::Off) => ("off", None),
        Some(AutoMerge::On { enabled_at_ms }) => ("on", enabled_at_ms),
    };
    execute_cached(
        tx,
        "UPDATE pull_requests SET auto_merge = ?2, auto_merge_enabled_ms = ?3,
                                  auto_merge_head = ?4, auto_merge_at_ms = ?5
         WHERE pk = ?1
           AND (auto_merge_at_ms IS NOT ?5
                OR (auto_merge, auto_merge_enabled_ms, auto_merge_head)
                   IS NOT (?2, ?3, ?4))",
        params![pk, word, enabled_at_ms, d.head_sha, started],
    )
    .map_err(|e| Error::cache("store whether auto-merge is on", e))?;
    Ok(())
}

fn record_read(tx: &Connection, pk: i64, details: Option<&PrDetails>, started: i64) -> Result<()> {
    let Some(read) = details.and_then(|d| d.read_by_viewer) else {
        return Ok(());
    };
    // `older` in SQL: a stored time far ahead is from before a clock step.
    execute_cached(
        tx,
        "UPDATE pull_requests SET read_by_viewer = ?2, read_by_viewer_at_ms = ?3
         WHERE pk = ?1
               AND (read_by_viewer_at_ms IS NOT ?3 OR read_by_viewer IS NOT ?2)
           AND (read_by_viewer_at_ms IS NULL OR ?3 >= read_by_viewer_at_ms
                OR read_by_viewer_at_ms - ?3 > ?4)",
        params![pk, read, started, CLOCK_STEP_MS],
    )
    .map_err(|e| Error::cache("store whether the PR was read", e))?;
    Ok(())
}

/// GitHub's rollup as `waiting_rollup` stores it: the state, `none` or
/// `unknown` (NEX-89).
pub(super) fn rollup_word(ci_state: Option<CiState>, ci_known: bool) -> &'static str {
    match (ci_known, ci_state) {
        (false, _) => "unknown",
        (true, None) => "none",
        (true, Some(s)) => s.as_str(),
    }
}

/// Store the workflows that wait for approval on a PR's head, read at
/// `started` (NEX-89). A read never replaces a newer one.
fn record_waiting(
    tx: &Connection,
    pk: i64,
    started: i64,
    w: &crate::provider::Waiting,
) -> Result<()> {
    execute_cached(
        tx,
        "UPDATE pull_requests SET waiting_head = ?2, waiting_count = ?3, waiting_rollup = ?4,
                                  waiting_at_ms = ?5
         WHERE pk = ?1 AND (coalesce(waiting_at_ms, ?5) <= ?5 OR waiting_at_ms > ?5 + ?6)",
        params![
            pk,
            w.head_sha,
            w.waiting.map(|n| to_i64(n, "waiting count")).transpose()?,
            rollup_word(w.ci_state, w.ci_known),
            started,
            CLOCK_STEP_MS
        ],
    )
    .map_err(|e| Error::cache("store waiting workflows", e))?;
    Ok(())
}

/// Store the waiting workflows read after a sync (NEX-89), in one
/// transaction. A PR no longer in the cache is skipped.
pub(super) fn record_waiting_reads(
    conn: &mut Connection,
    started: i64,
    reads: &[crate::provider::Waiting],
) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    for w in reads {
        let pk: Option<i64> = tx
            .query_row(
                "SELECT pk FROM pull_requests WHERE node_id = ?1",
                [&w.node_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| Error::cache("look up a PR", e))?;
        if let Some(pk) = pk {
            record_waiting(&tx, pk, started, w)?;
        }
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(())
}

/// Store that the workflows that wait on these heads cannot be counted
/// (#658), as of `started`: the host refused to answer for the PR, also
/// alone. The row says "not counted", and is due again with a new head or
/// rollup. A row whose head moved keeps what it has, and so does one with
/// an answer that still tells something: workflows that wait, or none for
/// the rollup the row shows.
pub(super) fn record_waiting_uncounted(
    conn: &mut Connection,
    started: i64,
    heads: &[(String, String)],
) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    for (node_id, head) in heads {
        execute_cached(
            &tx,
            "UPDATE pull_requests SET waiting_head = ?2, waiting_count = NULL,
                    waiting_rollup = CASE WHEN ci_known = 0 THEN 'unknown'
                                          ELSE coalesce(ci_state, 'none') END,
                    waiting_at_ms = ?3
             WHERE node_id = ?1 AND head_sha = ?2
               AND (waiting_head IS NOT ?2 OR waiting_count IS NULL
                    OR (waiting_count = 0
                        AND waiting_rollup IS NOT CASE WHEN ci_known = 0 THEN 'unknown'
                                                       ELSE coalesce(ci_state, 'none') END))
               AND (coalesce(waiting_at_ms, ?3) <= ?3 OR waiting_at_ms > ?3 + ?4)",
            params![node_id, head, started, CLOCK_STEP_MS],
        )
        .map_err(|e| Error::cache("store waiting workflows", e))?;
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(())
}

/// Store when my review was asked (NEX-261, `next::asked_at`), read at
/// `started` for each PR's `updated_at_ms` as it was due, in one
/// transaction. A read older than the stored one is skipped (a stored
/// time far ahead is from before a backward clock step); so is a PR no
/// longer in the cache.
pub(super) fn record_asks(
    conn: &mut Connection,
    started: i64,
    login: &str,
    teams: Option<&[String]>,
    reads: &[(crate::provider::ReviewAsks, i64)],
) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    for (asks, updated_ms) in reads {
        execute_cached(
            &tx,
            "UPDATE pull_requests SET asked_at_ms = ?2, asked_updated_ms = ?3, asked_read_ms = ?4
             WHERE node_id = ?1
               AND (coalesce(asked_read_ms, ?4) <= ?4 OR asked_read_ms > ?4 + ?5)",
            params![
                asks.node_id,
                crate::next::asked_at(asks, login, teams),
                updated_ms,
                started,
                CLOCK_STEP_MS
            ],
        )
        .map_err(|e| Error::cache("store review requests", e))?;
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(())
}

/// Store what changed since my latest review of some PRs (NEX-261), each
/// with the `updated_at_ms` it was read for, in one transaction. A read
/// that started before the stored one changes nothing, unless the stored
/// one is from after a backward clock step. A PR the cache does not hold
/// is skipped.
pub(super) fn record_since(
    conn: &mut Connection,
    started: i64,
    reads: &[(crate::provider::SinceMyReview, i64)],
) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    for (r, updated_ms) in reads {
        execute_cached(
            &tx,
            "INSERT INTO review_since (pr_pk, updated_ms, read_ms, head_oid, review_oid,
                                       review_at_ms, review_state, commits, forced, forced_more,
                                       dismissed_from, dismissed_by_push)
             SELECT pk, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12
             FROM pull_requests WHERE node_id = ?1
             ON CONFLICT (pr_pk) DO UPDATE SET
               updated_ms = excluded.updated_ms, read_ms = excluded.read_ms,
               head_oid = excluded.head_oid, review_oid = excluded.review_oid,
               review_at_ms = excluded.review_at_ms, review_state = excluded.review_state,
               commits = excluded.commits, forced = excluded.forced,
               forced_more = excluded.forced_more, dismissed_from = excluded.dismissed_from,
               dismissed_by_push = excluded.dismissed_by_push
             WHERE review_since.read_ms <= excluded.read_ms
                OR review_since.read_ms > excluded.read_ms + ?13",
            params![
                r.node_id,
                updated_ms,
                started,
                r.head_oid,
                r.review_oid,
                r.review_at_ms,
                r.review_state,
                r.commits.map(|n| i64::try_from(n).unwrap_or(i64::MAX)),
                i64::try_from(r.forced).unwrap_or(i64::MAX),
                r.forced_more,
                r.dismissed_from,
                r.dismissed_by_push,
                CLOCK_STEP_MS
            ],
        )
        .map_err(|e| Error::cache("store changes since your review", e))?;
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(())
}

/// Store the issues some PRs close (NEX-261), each with the
/// `updated_at_ms` it was read for, in one transaction. A read that
/// started before the stored one changes nothing, unless the stored one
/// is from after a backward clock step. A PR the cache does not hold is
/// skipped.
pub(super) fn record_links(
    conn: &mut Connection,
    started: i64,
    reads: &[(crate::provider::IssueLinks, i64)],
) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    for (r, updated_ms) in reads {
        execute_cached(
            &tx,
            "INSERT INTO issue_links (pr_pk, updated_ms, read_ms, links_json)
             SELECT pk, ?2, ?3, ?4 FROM pull_requests WHERE node_id = ?1
             ON CONFLICT (pr_pk) DO UPDATE SET
               updated_ms = excluded.updated_ms, read_ms = excluded.read_ms,
               links_json = excluded.links_json
             WHERE issue_links.read_ms <= excluded.read_ms
                OR issue_links.read_ms > excluded.read_ms + ?5",
            params![
                r.node_id,
                updated_ms,
                started,
                crate::links::to_stored(&r.links),
                CLOCK_STEP_MS
            ],
        )
        .map_err(|e| Error::cache("store issue links", e))?;
    }
    tx.commit().map_err(|e| Error::cache("commit write", e))?;
    Ok(())
}

/// Why the last read of the section's issue links failed (NEX-261);
/// `None`: it did not.
pub(super) fn record_links_error(
    conn: &Connection,
    section_key: &str,
    error: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE sync_state SET links_error = ?2 WHERE scope = ?1",
        params![section_scope(section_key), error],
    )
    .map_err(|e| Error::cache("store the issue-links error", e))?;
    Ok(())
}

/// Why the last read of the section's changes since my review failed
/// (NEX-261); `None`: it did not.
pub(super) fn record_since_error(
    conn: &Connection,
    section_key: &str,
    error: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE sync_state SET since_error = ?2 WHERE scope = ?1",
        params![section_scope(section_key), error],
    )
    .map_err(|e| Error::cache("store the since-review error", e))?;
    Ok(())
}

type DetailParams<'a> = (
    Option<&'static str>,
    Option<&'static str>,
    Option<&'a str>,
    Option<i64>,
);

fn details_params(details: Option<&PrDetails>, started: i64) -> DetailParams<'_> {
    match details {
        Some(d) => (
            d.review_decision.map(ReviewDecision::as_str),
            d.ci_state.map(CiState::as_str),
            d.head_sha.as_deref(),
            Some(started),
        ),
        None => (None, None, None, None),
    }
}

/// Store what changed since the viewer's review, for one PR and one pair
/// of commits. The pair decides the content, so a later fetch of the same
/// pair replaces it only if it started later.
pub(super) fn record_since_review(
    conn: &mut Connection,
    host: &Host,
    id: &PrId,
    started: i64,
    s: &crate::review::SinceReview,
) -> Result<()> {
    if &id.host != host {
        return Err(Error::Internal("review changes for another host".into()));
    }
    let json = |v: serde_json::Result<String>| {
        v.map_err(|e| Error::Internal(format!("cannot encode review changes: {e}")))
    };
    let commits = s
        .new_commits
        .as_ref()
        .map(|c| json(serde_json::to_string(c)))
        .transpose()?;
    let files = json(serde_json::to_string(&s.files))?;
    // A PR that is not cached is an error, as for a diff (NEX-52): the
    // session must not believe the pair is stored.
    let cached: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM pull_requests WHERE repo_db_id = ?1 AND number = ?2)",
            params![
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "PR number")?
            ],
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("look up PR for review changes", e))?;
    if !cached {
        return Err(Error::Internal(format!(
            "no cached PR {id} for its review changes"
        )));
    }
    let changed = conn
        .execute(
            "INSERT INTO review_changes (pr_pk, reviewed_oid, reviewed_at_ms, head_oid,
               fetched_at_ms, commits_json, force_pushes, reviewed_found, files_json,
               files_complete)
             SELECT pk, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11 FROM pull_requests
             WHERE repo_db_id = ?1 AND number = ?2
             ON CONFLICT (pr_pk) DO UPDATE SET
               reviewed_oid = excluded.reviewed_oid, reviewed_at_ms = excluded.reviewed_at_ms,
               head_oid = excluded.head_oid, fetched_at_ms = excluded.fetched_at_ms,
               commits_json = excluded.commits_json, force_pushes = excluded.force_pushes,
               reviewed_found = excluded.reviewed_found, files_json = excluded.files_json,
               files_complete = excluded.files_complete
             WHERE excluded.fetched_at_ms >= review_changes.fetched_at_ms
                OR review_changes.fetched_at_ms > excluded.fetched_at_ms + ?12
                OR excluded.reviewed_oid <> review_changes.reviewed_oid
                OR excluded.head_oid <> review_changes.head_oid",
            params![
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "PR number")?,
                s.reviewed.commit_oid,
                s.reviewed.submitted_at_ms,
                s.head_oid,
                started,
                commits,
                to_i64(s.force_pushes, "force push count")?,
                s.reviewed_found,
                files,
                s.files_complete,
                CLOCK_STEP_MS,
            ],
        )
        .map_err(|e| Error::cache("store review changes", e))?;
    if changed == 0 {
        tracing::debug!("review changes not stored: an older fetch");
    }
    Ok(())
}

/// Store a PR's diff: the whole set replaces the old one in one
/// transaction. A fetch that started before the stored one changes nothing.
pub(super) fn record_pr_diff(
    conn: &mut Connection,
    host: &Host,
    id: &PrId,
    started_ms: i64,
    d: &crate::diff::PrDiff,
) -> Result<()> {
    if &id.host != host {
        return Err(Error::Internal("a diff for another host".into()));
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let pk: Option<i64> = tx
        .query_row(
            "SELECT pk FROM pull_requests WHERE repo_db_id = ?1 AND number = ?2",
            params![
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "PR number")?
            ],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("look up PR for diff", e))?;
    let Some(pk) = pk else {
        return Err(Error::Internal(format!("no cached PR {id} for its diff")));
    };
    let changed = tx
        .execute(
            "INSERT INTO pr_diffs (pr_pk, head_oid, base_oid, files_total, fetched_at_ms,
               base_ref, blob_oids_known)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (pr_pk) DO UPDATE SET
               head_oid = excluded.head_oid, base_oid = excluded.base_oid,
               base_ref = excluded.base_ref,
               files_total = excluded.files_total, fetched_at_ms = excluded.fetched_at_ms,
               blob_oids_known = excluded.blob_oids_known
             WHERE excluded.fetched_at_ms >= pr_diffs.fetched_at_ms
                OR pr_diffs.fetched_at_ms > excluded.fetched_at_ms + ?8",
            params![
                pk,
                d.head_oid,
                d.base_oid,
                to_i64(d.files_total, "file count")?,
                started_ms,
                d.base_ref,
                d.blob_oids_known,
                CLOCK_STEP_MS
            ],
        )
        .map_err(|e| Error::cache("store diff", e))?;
    if changed == 1 {
        tx.execute("DELETE FROM pr_diff_files WHERE pr_pk = ?1", [pk])
            .map_err(|e| Error::cache("replace diff files", e))?;
        let mut insert = tx
            .prepare_cached(
                "INSERT INTO pr_diff_files (pr_pk, position, path, previous_path, status,
                   additions, deletions, patch, blob_oid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .map_err(|e| Error::cache("prepare diff files", e))?;
        for (i, f) in d.files.iter().enumerate() {
            insert
                .execute(params![
                    pk,
                    i as i64,
                    f.path,
                    f.previous_path,
                    f.status.as_str(),
                    to_i64(f.additions, "additions")?,
                    to_i64(f.deletions, "deletions")?,
                    f.patch,
                    f.blob_oid,
                ])
                .map_err(|e| Error::cache("store a diff file", e))?;
        }
        drop(insert);
        // Blobs only a replaced diff named go with it (NEX-72).
        tx.execute(
            "DELETE FROM blobs WHERE oid NOT IN
               (SELECT blob_oid FROM pr_diff_files WHERE blob_oid IS NOT NULL)",
            [],
        )
        .map_err(|e| Error::cache("remove old blobs", e))?;
    }
    tx.commit().map_err(|e| Error::cache("commit diff", e))
}

/// Store the viewer's Viewed marks on a PR's files (NEX-156), and the
/// file list the same read gave (NEX-173), in one transaction (#931): a
/// reader never sees the marks of one read with the files of another.
/// A read that started before the stored one (`read_ms`) changes
/// nothing, unless the clock stepped back. A read of another head, or a
/// complete one, replaces the whole set: marks of another head are never
/// current. A cut read of the same head sets the marks it read and keeps
/// the others (#931), except the marks of `sent` paths: the user just
/// sent those, so a stored mark the read did not give again is not
/// known. The set keeps the time of its oldest mark: a cut read moves it
/// only when it read every stored path again.
pub(super) fn record_pr_viewed(
    conn: &mut Connection,
    host: &Host,
    id: &PrId,
    started_ms: i64,
    v: &crate::diff::ViewedFiles,
    files: Option<&crate::files::FileList>,
    sent: &[String],
) -> Result<()> {
    if &id.host != host {
        return Err(Error::Internal("viewed marks for another host".into()));
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let pk: Option<i64> = tx
        .query_row(
            "SELECT pk FROM pull_requests WHERE repo_db_id = ?1 AND number = ?2",
            params![
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "PR number")?
            ],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("look up PR for viewed marks", e))?;
    let Some(pk) = pk else {
        return Err(Error::Internal(format!("no cached PR {id} for its marks")));
    };
    let stored: Option<(String, i64, i64)> = tx
        .query_row(
            "SELECT head_oid, fetched_at_ms, coalesce(read_ms, fetched_at_ms)
             FROM pr_viewed WHERE pr_pk = ?1",
            [pk],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read stored viewed marks", e))?;
    match stored {
        Some((_, _, read)) if older(started_ms, read) => {}
        Some((head, at, _)) if head == v.head_oid && !v.complete => {
            merge_viewed(&tx, pk, started_ms, at, v, sent)?;
        }
        _ => {
            tx.execute(
                "INSERT INTO pr_viewed (pr_pk, head_oid, complete, fetched_at_ms, read_ms)
                 VALUES (?1, ?2, ?3, ?4, ?4)
                 ON CONFLICT (pr_pk) DO UPDATE SET
                   head_oid = excluded.head_oid, complete = excluded.complete,
                   fetched_at_ms = excluded.fetched_at_ms, read_ms = excluded.read_ms",
                params![pk, v.head_oid, v.complete, started_ms],
            )
            .map_err(|e| Error::cache("store viewed marks", e))?;
            tx.execute("DELETE FROM pr_viewed_files WHERE pr_pk = ?1", [pk])
                .map_err(|e| Error::cache("replace viewed marks", e))?;
            store_viewed_marks(&tx, pk, &v.files)?;
        }
    }
    if let Some(list) = files {
        store_file_list(&tx, pk, list)?;
    }
    tx.commit()
        .map_err(|e| Error::cache("commit viewed marks", e))
}

/// A cut read of the stored head (#931): its marks replace the stored
/// marks of the same paths, and the other stored marks stay, except
/// those of `sent` paths, which become unknown. The set stays as
/// complete as it was, unless a mark became unknown.
fn merge_viewed(
    tx: &Connection,
    pk: i64,
    started_ms: i64,
    stored_at_ms: i64,
    v: &crate::diff::ViewedFiles,
    sent: &[String],
) -> Result<()> {
    let read: std::collections::HashSet<&str> = v.files.iter().map(|(p, _)| p.as_str()).collect();
    let mut forgot = false;
    for path in sent.iter().filter(|p| !read.contains(p.as_str())) {
        let gone = execute_cached(
            tx,
            "DELETE FROM pr_viewed_files WHERE pr_pk = ?1 AND path = ?2",
            params![pk, path],
        )
        .map_err(|e| Error::cache("forget a sent viewed mark", e))?;
        forgot |= gone > 0;
    }
    let mut stmt = tx
        .prepare_cached("SELECT path FROM pr_viewed_files WHERE pr_pk = ?1")
        .map_err(|e| Error::cache("prepare viewed marks", e))?;
    let paths = stmt
        .query_map([pk], |r| r.get::<_, String>(0))
        .map_err(|e| Error::cache("read viewed marks", e))?;
    let mut kept = false;
    for path in paths {
        let path = path.map_err(|e| Error::cache("read a viewed mark", e))?;
        kept |= !read.contains(path.as_str());
    }
    drop(stmt);
    let at = if kept { stored_at_ms } else { started_ms };
    tx.execute(
        "UPDATE pr_viewed SET fetched_at_ms = ?2, read_ms = ?3,
           complete = complete AND NOT ?4
         WHERE pr_pk = ?1",
        params![pk, at, started_ms, forgot],
    )
    .map_err(|e| Error::cache("store viewed marks", e))?;
    store_viewed_marks(tx, pk, &v.files)
}

fn store_viewed_marks(
    tx: &Connection,
    pk: i64,
    files: &[(String, crate::diff::Viewed)],
) -> Result<()> {
    let mut insert = tx
        .prepare_cached(
            "INSERT INTO pr_viewed_files (pr_pk, path, state) VALUES (?1, ?2, ?3)
             ON CONFLICT (pr_pk, path) DO UPDATE SET state = excluded.state",
        )
        .map_err(|e| Error::cache("prepare viewed marks", e))?;
    for (path, state) in files {
        insert
            .execute(params![pk, path, state.as_str()])
            .map_err(|e| Error::cache("store a viewed mark", e))?;
    }
    Ok(())
}

/// Store PRs' changed files (NEX-173), by node ID, in one transaction.
/// Each list replaces the PR's stored one, unless that one was read
/// later (and the clock did not step back), or it is a longer list for
/// the same head and base: a cut list never replaces a whole one. A PR
/// the cache does not hold is left out. Returns how many were stored.
pub(super) fn record_pr_files(
    conn: &mut Connection,
    lists: &[(String, crate::files::FileList)],
) -> Result<usize> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let mut stored = 0;
    for (node_id, list) in lists {
        let pk: Option<i64> = tx
            .query_row(
                "SELECT pk FROM pull_requests WHERE node_id = ?1",
                [node_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| Error::cache("look up PR for its files", e))?;
        let Some(pk) = pk else {
            continue;
        };
        if store_file_list(&tx, pk, list)? {
            stored += 1;
        }
    }
    tx.commit()
        .map_err(|e| Error::cache("commit file lists", e))?;
    Ok(stored)
}

/// Store one PR's file list, as `record_pr_files` says. Returns whether
/// it was stored.
fn store_file_list(tx: &Connection, pk: i64, list: &crate::files::FileList) -> Result<bool> {
    let changed = tx
        .execute(
            "INSERT INTO pr_file_lists
               (pr_pk, head_oid, base_ref, listed, total, areas_json, fetched_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (pr_pk) DO UPDATE SET
               head_oid = excluded.head_oid, base_ref = excluded.base_ref,
               listed = excluded.listed, total = excluded.total,
               areas_json = excluded.areas_json, fetched_at_ms = excluded.fetched_at_ms
             WHERE (excluded.fetched_at_ms >= pr_file_lists.fetched_at_ms
                    OR pr_file_lists.fetched_at_ms > excluded.fetched_at_ms + ?8)
               AND NOT (excluded.head_oid = pr_file_lists.head_oid
                        AND excluded.base_ref = pr_file_lists.base_ref
                        AND excluded.listed < pr_file_lists.listed)",
            params![
                pk,
                list.head_oid,
                list.base_ref,
                to_i64(list.files.len() as u64, "file count")?,
                to_i64(list.total, "file total")?,
                crate::files::Areas::to_json(&crate::files::areas(&list.files)),
                list.fetched_at_ms,
                CLOCK_STEP_MS
            ],
        )
        .map_err(|e| Error::cache("store a file list", e))?;
    if changed == 0 {
        return Ok(false);
    }
    tx.execute("DELETE FROM pr_file_list_files WHERE pr_pk = ?1", [pk])
        .map_err(|e| Error::cache("replace a file list", e))?;
    let mut insert = tx
        .prepare_cached(
            "INSERT INTO pr_file_list_files (pr_pk, path, additions, deletions, change_type)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .map_err(|e| Error::cache("prepare a file list", e))?;
    for f in &list.files {
        insert
            .execute(params![
                pk,
                f.path,
                to_i64(f.additions, "additions")?,
                to_i64(f.deletions, "deletions")?,
                f.change.map(crate::files::ChangeType::as_str)
            ])
            .map_err(|e| Error::cache("store a changed file", e))?;
    }
    Ok(true)
}

/// The outcome of a section's file-list read (NEX-173): why it failed,
/// or `None` after a good read. Stored lists stay either way.
pub(super) fn record_files_error(
    conn: &Connection,
    section_key: &str,
    error: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE sync_state SET files_error = ?2 WHERE scope = ?1",
        params![section_scope(section_key), error],
    )
    .map_err(|e| Error::cache("store the file-list error", e))?;
    Ok(())
}

/// Store a PR's commit list (NEX-33), replacing the stored one unless that
/// is newer (by fetch start), or longer for the same head and base: a cut
/// read never replaces a longer one. A new base can make the list shorter
/// under the same head (NEX-239: a retarget, or a lower layer merged into
/// the base): then the newer read wins. Returns whether it was stored; a
/// PR not in the cache stores nothing.
pub(super) fn record_pr_commits(
    conn: &mut Connection,
    host: &Host,
    id: &PrId,
    list: &crate::xray::CommitList,
) -> Result<bool> {
    if &id.host != host {
        return Ok(false);
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let pk: Option<i64> = tx
        .query_row(
            "SELECT pk FROM pull_requests WHERE repo_db_id = ?1 AND number = ?2",
            params![
                to_i64(id.repo_db_id, "repo ID")?,
                to_i64(id.number, "PR number")?
            ],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("look up PR for its commits", e))?;
    let Some(pk) = pk else {
        return Ok(false);
    };
    // A timeline never loses a force push: a read with fewer than the
    // stored list's came from an older copy (NEX-233). So that no stored
    // answer stays for good, such a read a day after the first refusal is
    // stored all the same. Only a read newer by its fetch start counts:
    // an older one is refused below anyway.
    if let Some(v) = &list.versions {
        let (stored, stored_at, since): (i64, Option<i64>, Option<i64>) = tx
            .query_row(
                "SELECT (SELECT count(*) FROM pr_timeline_events
                         WHERE pr_pk = ?1 AND kind = 'head_force_push'),
                        (SELECT fetched_at_ms FROM pr_commit_lists WHERE pr_pk = ?1),
                        (SELECT refused_since_ms FROM pr_version_reads WHERE pr_pk = ?1)",
                [pk],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| Error::cache("count stored force pushes", e))?;
        let newer = stored_at
            .is_none_or(|at| list.fetched_at_ms >= at || at > list.fetched_at_ms + CLOCK_STEP_MS);
        let fewer = stored > to_i64(v.force_pushes() as u64, "force pushes")?;
        let given_up = since.is_some_and(|s| list.fetched_at_ms - s >= REFUSED_FOR_MS);
        if newer && fewer && !given_up {
            tx.execute(
                "UPDATE pr_version_reads SET refusals = refusals + 1,
                   refused_since_ms = coalesce(refused_since_ms, ?2)
                 WHERE pr_pk = ?1",
                params![pk, list.fetched_at_ms],
            )
            .map_err(|e| Error::cache("count a refused read", e))?;
            tx.commit()
                .map_err(|e| Error::cache("commit a refused read", e))?;
            return Ok(false);
        }
    }
    // Taken from the stored list before this read replaces it (NEX-427).
    let left = base_change_left(&tx, pk, list)?;
    // GitHub lists the commits on the head that are not on the base
    // (`baseRefOid`). For the same head and base, a shorter list is an
    // old copy. A base not known (a list stored before NEX-233) is the
    // same only as another base not known.
    let changed = tx
        .execute(
            "INSERT INTO pr_commit_lists (pr_pk, head_oid, listed, total, fetched_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (pr_pk) DO UPDATE SET
               head_oid = excluded.head_oid, listed = excluded.listed,
               total = excluded.total, fetched_at_ms = excluded.fetched_at_ms
             WHERE (excluded.fetched_at_ms >= pr_commit_lists.fetched_at_ms
                    OR pr_commit_lists.fetched_at_ms > excluded.fetched_at_ms + ?6)
               AND NOT (excluded.head_oid = pr_commit_lists.head_oid
                        AND excluded.listed < pr_commit_lists.listed
                        AND ?7 IS (SELECT base_oid FROM pr_version_reads WHERE pr_pk = ?1))",
            params![
                pk,
                list.head_oid,
                to_i64(list.commits.len() as u64, "commit count")?,
                to_i64(list.total, "commit total")?,
                list.fetched_at_ms,
                CLOCK_STEP_MS,
                list.versions.as_ref().map(|v| v.base_oid.as_str())
            ],
        )
        .map_err(|e| Error::cache("store a commit list", e))?;
    if changed == 0 {
        return Ok(false);
    }
    tx.execute("DELETE FROM pr_commit_list_commits WHERE pr_pk = ?1", [pk])
        .map_err(|e| Error::cache("replace a commit list", e))?;
    {
        let mut insert = tx
            .prepare_cached(
                "INSERT INTO pr_commit_list_commits
                   (pr_pk, position, oid, headline, author_name, author_login, authored_at_ms,
                    committed_at_ms, additions, deletions, changed_files, facts_known, ci_state,
                    parent_count, first_parent)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )
            .map_err(|e| Error::cache("prepare a commit list", e))?;
        for (i, c) in list.commits.iter().enumerate() {
            insert
                .execute(params![
                    pk,
                    to_i64(i as u64, "commit position")?,
                    c.oid,
                    c.headline,
                    c.author_name,
                    c.author_login,
                    c.authored_at_ms,
                    c.committed_at_ms,
                    to_i64(c.additions, "additions")?,
                    to_i64(c.deletions, "deletions")?,
                    c.changed_files
                        .map(|n| to_i64(n, "changed files"))
                        .transpose()?,
                    c.facts.is_some(),
                    c.facts.as_ref().and_then(|f| f.ci).map(|ci| ci.as_str()),
                    c.facts
                        .as_ref()
                        .map(|f| to_i64(f.parent_count, "parent count"))
                        .transpose()?,
                    c.facts.as_ref().and_then(|f| f.first_parent.as_deref()),
                ])
                .map_err(|e| Error::cache("store a commit", e))?;
        }
    }
    tx.execute("DELETE FROM pr_version_reads WHERE pr_pk = ?1", [pk])
        .map_err(|e| Error::cache("replace a version read", e))?;
    if let Some(v) = &list.versions {
        record_version_facts(&tx, pk, v, list.fetched_at_ms)?;
    }
    if let Some(left) = left {
        record_base_change_left(&tx, pk, &left, list.fetched_at_ms)?;
    }
    tx.commit()
        .map_err(|e| Error::cache("commit a commit list", e))?;
    Ok(true)
}

/// What two reads of a PR's commit list tell about one base change
/// (NEX-427).
struct BaseChangeLeft<'a> {
    event_id: &'a str,
    head_oid: &'a str,
    from_base_oid: String,
    to_base_oid: &'a str,
    /// In the order of the list before.
    oids: Vec<String>,
}

/// The commits that left the PR with a base change: those of the stored
/// list that `list` lacks. Known only when both reads are whole (every
/// commit and every timeline event GitHub counted is there), under the
/// same head, on two base commits, the only event `list` holds that the
/// stored read did not is one base change, and the stored read was on
/// the branch that change left (`from_ref`) and `list` on the one it
/// went to (`to_ref`). Otherwise `None`: not known. A force push gives a
/// new head (and a new event), a cut list may lack a commit that is
/// still in the PR, and a list read after the base change, before
/// GitHub listed it, already has the new branch: its later commits are
/// the new branch moving, not the base change (review of #618). Branch
/// names, not times: GitHub's event time and gic's clock differ.
fn base_change_left<'a>(
    tx: &rusqlite::Transaction<'_>,
    pk: i64,
    list: &'a crate::xray::CommitList,
) -> Result<Option<BaseChangeLeft<'a>>> {
    use crate::xray::versions::EventKind;
    let Some(v) = &list.versions else {
        return Ok(None);
    };
    let whole = list.commits.len() as u64 == list.total && v.events.len() as u64 == v.events_total;
    if !whole || !v.events.iter().any(|e| e.kind == EventKind::BaseChange) {
        return Ok(None);
    }
    type Before = (String, i64, i64, String, i64, Option<String>);
    let before: Option<Before> = tx
        .query_row(
            "SELECT l.head_oid, l.listed, l.total, r.base_oid, r.events_total, r.base_ref
             FROM pr_commit_lists l JOIN pr_version_reads r ON r.pr_pk = l.pr_pk
             WHERE l.pr_pk = ?1",
            [pk],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(|e| Error::cache("read the list before a base change", e))?;
    let Some((head, listed, total, base, events_total, base_ref)) = before else {
        return Ok(None);
    };
    if head != list.head_oid || listed != total || base == v.base_oid {
        return Ok(None);
    }
    let old_events: std::collections::HashSet<String> = tx
        .prepare_cached("SELECT event_id FROM pr_timeline_events WHERE pr_pk = ?1")
        .and_then(|mut s| {
            s.query_map([pk], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()
        })
        .map_err(|e| Error::cache("read the events before a base change", e))?;
    if to_i64(old_events.len() as u64, "events")? != events_total {
        return Ok(None);
    }
    let mut new = v.events.iter().filter(|e| !old_events.contains(&e.id));
    let (Some(event), None) = (new.next(), new.next()) else {
        return Ok(None);
    };
    let named = |a: &Option<String>, b: &Option<String>| a.is_some() && a == b;
    if event.kind != EventKind::BaseChange
        || !named(&base_ref, &event.from_ref)
        || !named(&v.base_ref, &event.to_ref)
    {
        return Ok(None);
    }
    let after: std::collections::HashSet<&str> =
        list.commits.iter().map(|c| c.oid.as_str()).collect();
    let oids = tx
        .prepare_cached("SELECT oid FROM pr_commit_list_commits WHERE pr_pk = ?1 ORDER BY position")
        .and_then(|mut s| {
            s.query_map([pk], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|e| Error::cache("read the list before a base change", e))?
        .into_iter()
        .filter(|o| !after.contains(o.as_str()))
        .collect();
    Ok(Some(BaseChangeLeft {
        event_id: &event.id,
        head_oid: &list.head_oid,
        from_base_oid: base,
        to_base_oid: &v.base_oid,
        oids,
    }))
}

/// Store what two reads told about a base change. A base change keeps
/// what it first stored: a later read never rewrites it.
fn record_base_change_left(
    tx: &rusqlite::Transaction<'_>,
    pk: i64,
    left: &BaseChangeLeft<'_>,
    fetched_at_ms: i64,
) -> Result<()> {
    let new = tx
        .execute(
            "INSERT INTO pr_base_change_reads
               (pr_pk, event_id, head_oid, from_base_oid, to_base_oid, fetched_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (pr_pk, event_id) DO NOTHING",
            params![
                pk,
                left.event_id,
                left.head_oid,
                left.from_base_oid,
                left.to_base_oid,
                fetched_at_ms
            ],
        )
        .map_err(|e| Error::cache("store a base change read", e))?;
    if new == 0 {
        return Ok(());
    }
    let mut insert = tx
        .prepare_cached(
            "INSERT INTO pr_base_change_left (pr_pk, event_id, position, oid)
             VALUES (?1, ?2, ?3, ?4)",
        )
        .map_err(|e| Error::cache("prepare commits that left", e))?;
    for (i, oid) in left.oids.iter().enumerate() {
        insert
            .execute(params![
                pk,
                left.event_id,
                to_i64(i as u64, "position")?,
                oid
            ])
            .map_err(|e| Error::cache("store a commit that left", e))?;
    }
    Ok(())
}

/// How long after the first refusal a read with fewer force pushes is
/// still refused.
const REFUSED_FOR_MS: i64 = 24 * 60 * 60 * 1000;

/// The versions part of a commit list read (NEX-233), in its transaction.
fn record_version_facts(
    tx: &rusqlite::Transaction<'_>,
    pk: i64,
    v: &crate::xray::versions::Facts,
    fetched_at_ms: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO pr_version_reads (pr_pk, base_oid, opened_at_ms, events_listed, events_total,
                                       reviews_listed, reviews_total, fetched_at_ms, base_ref)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            pk,
            v.base_oid,
            v.opened_at_ms,
            to_i64(v.events_listed, "events listed")?,
            to_i64(v.events_total, "events total")?,
            to_i64(v.reviews_listed, "reviews listed")?,
            to_i64(v.reviews_total, "reviews total")?,
            fetched_at_ms,
            v.base_ref,
        ],
    )
    .map_err(|e| Error::cache("store a version read", e))?;
    let mut event = tx
        .prepare_cached(
            "INSERT INTO pr_timeline_events (pr_pk, event_id, position, kind, occurred_at_ms,
                 actor_login, before_oid, before_headline, before_ci, after_oid, after_ci,
                 from_ref, to_ref, automatic)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        )
        .map_err(|e| Error::cache("prepare timeline events", e))?;
    for (i, e) in v.events.iter().enumerate() {
        event
            .execute(params![
                pk,
                e.id,
                to_i64(i as u64, "event position")?,
                e.kind.as_str(),
                e.at_ms,
                e.actor,
                e.before,
                e.before_headline,
                e.before_ci.map(|c| c.as_str()),
                e.after,
                e.after_ci.map(|c| c.as_str()),
                e.from_ref,
                e.to_ref,
                e.automatic,
            ])
            .map_err(|e| Error::cache("store a timeline event", e))?;
    }
    let mut review = tx
        .prepare_cached(
            "INSERT INTO pr_version_reviews (pr_pk, review_id, position, author_login, state,
                 submitted_at_ms, commit_oid)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .map_err(|e| Error::cache("prepare reviews", e))?;
    for (i, r) in v.reviews.iter().enumerate() {
        review
            .execute(params![
                pk,
                r.id,
                to_i64(i as u64, "review position")?,
                r.author,
                r.state.as_str(),
                r.submitted_at_ms,
                r.commit,
            ])
            .map_err(|e| Error::cache("store a review", e))?;
    }
    Ok(())
}

/// Store one commit's files (NEX-33). A commit never changes: a whole
/// stored list stays, and a cut one is replaced only by one at least as
/// long. Only a commit that a stored commit list of the repo names is
/// kept: the daily prune would remove it at once. Returns whether it was
/// stored.
pub(super) fn record_commit_files(
    conn: &mut Connection,
    repo_db_id: u64,
    oid: &str,
    files: &crate::xray::CommitFiles,
) -> Result<bool> {
    let repo = to_i64(repo_db_id, "repo ID")?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let named: bool = tx
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM pr_commit_list_commits c
                            JOIN pull_requests p ON p.pk = c.pr_pk
                            WHERE c.oid = ?2 AND p.repo_db_id = ?1)",
            params![repo, oid],
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("look up a commit", e))?;
    if !named {
        return Ok(false);
    }
    let changed = tx
        .execute(
            "INSERT INTO commit_file_lists (repo_db_id, oid, listed, complete, fetched_at_ms,
                                            patches)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (repo_db_id, oid) DO UPDATE SET
               listed = excluded.listed, complete = excluded.complete,
               fetched_at_ms = excluded.fetched_at_ms, patches = excluded.patches
             WHERE excluded.listed >= commit_file_lists.listed
               AND (commit_file_lists.complete = 0
                    OR (commit_file_lists.patches = 0 AND excluded.patches = 1))",
            params![
                repo,
                oid,
                to_i64(files.files.len() as u64, "file count")?,
                files.complete,
                files.fetched_at_ms,
                files.patches
            ],
        )
        .map_err(|e| Error::cache("store a commit's files", e))?;
    if changed == 0 {
        return Ok(false);
    }
    tx.execute(
        "DELETE FROM commit_files WHERE repo_db_id = ?1 AND oid = ?2",
        params![repo, oid],
    )
    .map_err(|e| Error::cache("replace a commit's files", e))?;
    {
        let mut insert = tx
            .prepare_cached(
                "INSERT INTO commit_files (repo_db_id, oid, position, path, previous_path,
                                           status, additions, deletions, patch)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .map_err(|e| Error::cache("prepare a commit's files", e))?;
        for (i, f) in files.files.iter().enumerate() {
            insert
                .execute(params![
                    repo,
                    oid,
                    to_i64(i as u64, "file position")?,
                    f.path,
                    f.previous_path,
                    f.status.as_str(),
                    f.lines
                        .map(|l| to_i64(l.additions, "additions"))
                        .transpose()?,
                    f.lines
                        .map(|l| to_i64(l.deletions, "deletions"))
                        .transpose()?,
                    f.patch.as_deref().filter(|_| files.patches),
                ])
                .map_err(|e| Error::cache("store a commit's file", e))?;
        }
    }
    tx.commit()
        .map_err(|e| Error::cache("commit a commit's files", e))?;
    Ok(true)
}

/// The stored key of PR `id`, if the cache holds it.
fn pr_pk(tx: &rusqlite::Transaction<'_>, id: &PrId) -> Result<Option<i64>> {
    tx.query_row(
        "SELECT pk FROM pull_requests WHERE repo_db_id = ?1 AND number = ?2",
        params![
            to_i64(id.repo_db_id, "repo ID")?,
            to_i64(id.number, "PR number")?
        ],
        |r| r.get(0),
    )
    .optional()
    .map_err(|e| Error::cache("look up a PR", e))
}

/// A compared file by its path and the objects at both heads.
type FileKey = (String, Option<String>, Option<String>);
/// A stored count: additions, deletions, why there is none.
type StoredCount = (Option<i64>, Option<i64>, Option<String>);

/// Store a compare of two versions of PR `id` (NEX-233), whole. A stored
/// compare of the same heads is replaced only by a newer read (by fetch
/// start). Returns whether it was stored; a PR not in the cache stores
/// nothing.
pub(super) fn record_version_compare(
    conn: &mut Connection,
    host: &Host,
    id: &PrId,
    c: &crate::xray::compare::Compare,
) -> Result<bool> {
    if &id.host != host {
        return Ok(false);
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let Some(pk) = pr_pk(&tx, id)? else {
        return Ok(false);
    };
    let stored_at: Option<i64> = tx
        .query_row(
            "SELECT fetched_at_ms FROM version_compares
             WHERE pr_pk = ?1 AND a_oid = ?2 AND b_oid = ?3",
            params![pk, c.a, c.b],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("look up a compare", e))?;
    if stored_at.is_some_and(|at| at >= c.fetched_at_ms) {
        return Ok(false);
    }
    // Counts gic made itself are kept for the same path and objects: two
    // blobs never change.
    let mut kept: std::collections::HashMap<FileKey, StoredCount> =
        std::collections::HashMap::new();
    if c.how == crate::xray::compare::How::Rewritten {
        let mut stmt = tx
            .prepare_cached(
                "SELECT path, a_blob, b_blob, additions, deletions, no_count
                 FROM version_compare_files
                 WHERE pr_pk = ?1 AND a_oid = ?2 AND b_oid = ?3
                   AND (additions IS NOT NULL OR no_count IS NOT NULL)",
            )
            .map_err(|e| Error::cache("prepare stored counts", e))?;
        let rows = stmt
            .query_map(params![pk, c.a, c.b], |r| {
                Ok((
                    (r.get(0)?, r.get(1)?, r.get(2)?),
                    (r.get(3)?, r.get(4)?, r.get(5)?),
                ))
            })
            .map_err(|e| Error::cache("read stored counts", e))?;
        for row in rows {
            let (key, counts) = row.map_err(|e| Error::cache("read a stored count", e))?;
            kept.insert(key, counts);
        }
    }
    // The files go with their compare (ON DELETE CASCADE).
    tx.execute(
        "DELETE FROM version_compares WHERE pr_pk = ?1 AND a_oid = ?2 AND b_oid = ?3",
        params![pk, c.a, c.b],
    )
    .map_err(|e| Error::cache("replace a compare", e))?;
    tx.execute(
        "INSERT INTO version_compares (pr_pk, a_oid, b_oid, base_oid, a_base, b_base, how,
                                       complete, fetched_at_ms, own_complete)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            pk,
            c.a,
            c.b,
            c.base_oid,
            c.a_base,
            c.b_base,
            c.how.as_str(),
            c.complete,
            c.fetched_at_ms,
            c.own_complete
        ],
    )
    .map_err(|e| Error::cache("store a compare", e))?;
    {
        let mut insert = tx
            .prepare_cached(
                "INSERT INTO version_compare_files (pr_pk, a_oid, b_oid, position, path,
                   previous_path, status, is_dir, a_blob, b_blob, additions, deletions,
                   no_count, from_base, own_additions, own_deletions, was_additions,
                   was_deletions)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                         ?17, ?18)",
            )
            .map_err(|e| Error::cache("prepare a compare's files", e))?;
        for (i, f) in c.files.iter().enumerate() {
            let (mut additions, mut deletions) = counts(f.lines)?;
            let own = own_counts(f.lines)?;
            let mut no_count = f.lines.no_count().map(str::to_owned);
            if f.lines == crate::xray::compare::Lines::NotCounted && !f.dir {
                let key = (f.path.clone(), f.a_blob.clone(), f.b_blob.clone());
                if let Some((a, d, n)) = kept.get(&key) {
                    (additions, deletions, no_count) = (*a, *d, n.clone());
                }
            }
            insert
                .execute(params![
                    pk,
                    c.a,
                    c.b,
                    to_i64(i as u64, "file position")?,
                    f.path,
                    f.previous_path,
                    f.status.as_str(),
                    f.dir,
                    f.a_blob,
                    f.b_blob,
                    additions,
                    deletions,
                    no_count,
                    f.from_base,
                    own[0],
                    own[1],
                    own[2],
                    own[3],
                ])
                .map_err(|e| Error::cache("store a compared file", e))?;
        }
    }
    tx.commit()
        .map_err(|e| Error::cache("commit a compare", e))?;
    Ok(true)
}

/// A file's counts as the two count columns.
fn counts(l: crate::xray::compare::Lines) -> Result<(Option<i64>, Option<i64>)> {
    Ok(match l {
        crate::xray::compare::Lines::Counted {
            additions,
            deletions,
        } => (
            Some(to_i64(additions, "additions")?),
            Some(to_i64(deletions, "deletions")?),
        ),
        _ => (None, None),
    })
}

/// After a new base, the PR's own change as the four own columns
/// (NEX-247): `own_additions`, `own_deletions`, `was_additions`,
/// `was_deletions`. It comes with the compare's read (GitHub's counts).
fn own_counts(l: crate::xray::compare::Lines) -> Result<[Option<i64>; 4]> {
    Ok(match l {
        crate::xray::compare::Lines::Own(o) => [
            Some(to_i64(o.now.additions, "additions")?),
            Some(to_i64(o.now.deletions, "deletions")?),
            Some(to_i64(o.was.additions, "additions")?),
            Some(to_i64(o.was.deletions, "deletions")?),
        ],
        _ => [None; 4],
    })
}

/// Store line counts of a stored compare's files (NEX-233), by place,
/// in one transaction. A count fills only a file that is not counted
/// yet and is still the file counted (same path and objects): a compare
/// read again meanwhile keeps its own rows.
pub(super) fn record_compare_counts(
    conn: &mut Connection,
    host: &Host,
    id: &PrId,
    a: &str,
    b: &str,
    files: &[(
        usize,
        crate::xray::compare::CompareFile,
        crate::xray::compare::Lines,
    )],
) -> Result<()> {
    if &id.host != host {
        return Ok(());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let Some(pk) = pr_pk(&tx, id)? else {
        return Ok(());
    };
    {
        let mut update = tx
            .prepare_cached(
                "UPDATE version_compare_files SET additions = ?6, deletions = ?7, no_count = ?8
                 WHERE pr_pk = ?1 AND a_oid = ?2 AND b_oid = ?3 AND position = ?4 AND path = ?5
                   AND a_blob IS ?9 AND b_blob IS ?10
                   AND additions IS NULL AND no_count IS NULL",
            )
            .map_err(|e| Error::cache("prepare counts", e))?;
        for (i, f, lines) in files {
            if *lines == crate::xray::compare::Lines::NotCounted {
                continue;
            }
            let (additions, deletions) = counts(*lines)?;
            update
                .execute(params![
                    pk,
                    a,
                    b,
                    to_i64(*i as u64, "file position")?,
                    f.path,
                    additions,
                    deletions,
                    lines.no_count(),
                    f.a_blob,
                    f.b_blob,
                ])
                .map_err(|e| Error::cache("store counts", e))?;
        }
    }
    tx.commit().map_err(|e| Error::cache("commit counts", e))?;
    Ok(())
}

/// Store blobs read for syntax colour (NEX-72), those a stored diff still
/// names; a blob another fetch removed meanwhile is not kept. A stored
/// blob never changes.
pub(super) fn record_blobs(
    conn: &mut Connection,
    started_ms: i64,
    blobs: &[(String, crate::diff::Blob)],
) -> Result<()> {
    use crate::diff::Blob;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    {
        let mut insert = tx
            .prepare_cached(
                "INSERT INTO blobs (oid, kind, text, fetched_at_ms)
                 SELECT ?1, ?2, ?3, ?4
                 WHERE EXISTS (SELECT 1 FROM pr_diff_files WHERE blob_oid = ?1)
                 ON CONFLICT (oid) DO NOTHING",
            )
            .map_err(|e| Error::cache("prepare blobs", e))?;
        for (oid, blob) in blobs {
            let (kind, text) = match blob {
                Blob::Text(t) => ("text", Some(t.as_str())),
                Blob::Binary => ("binary", None),
                Blob::TooLarge => ("too_large", None),
            };
            insert
                .execute(params![oid, kind, text, started_ms])
                .map_err(|e| Error::cache("store blob", e))?;
        }
    }
    tx.commit().map_err(|e| Error::cache("commit blobs", e))
}

/// Store the failed jobs of a run's attempt and its job count (NEX-304).
/// Only for the attempt stored, and only when it and each job ended: else
/// the jobs are of another attempt, or can still change. The caller read
/// them after the attempt ended (`run_attempt`): a list read before can lack
/// jobs. `false`: nothing is stored.
pub(super) fn record_run_jobs(
    conn: &Connection,
    full_name: &str,
    run_id: u64,
    attempt: u32,
    jobs: &[crate::rerun::JobInfo],
) -> Result<bool> {
    if jobs.iter().any(|j| j.status != "completed") {
        return Ok(false);
    }
    let failed: Vec<_> = jobs.iter().filter(|j| j.failed()).collect();
    let failed = serde_json::to_string(&failed)
        .map_err(|e| Error::Internal(format!("failed jobs as JSON: {e}")))?;
    let run = to_i64(run_id, "run ID")?;
    let total = to_i64(jobs.len() as u64, "job count")?;
    conn.prepare_cached(
        "UPDATE workflow_runs SET jobs = ?4, failed_jobs = ?5
         WHERE run_id = ?1 AND attempt = ?3 AND status = 'completed'
           AND repo_db_id = (SELECT repo_db_id FROM repos WHERE full_name = ?2)",
    )
    .and_then(|mut s| s.execute(params![run, full_name, attempt, total, failed]))
    .map(|n| n > 0)
    .map_err(|e| Error::cache(format!("store the jobs of run {run_id}"), e))
}

/// Store one repo's event sync in one transaction: new events (stored
/// once; a known key changes nothing) and where the history stands. A
/// daily prune removes the old ones (`prune_events`).
///
/// A sync that started before the stored success (`older`; another
/// process's manual sync may finish first, #417) adds its events but
/// leaves the state: ETag, newest key, history and cursor describe the
/// newer read. One older than the last attempt still stores its newer
/// data, but keeps that attempt's error.
pub(super) fn record_repo_events(
    conn: &mut Connection,
    r: &crate::events::RepoEvents,
    started_ms: i64,
) -> Result<usize> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let repo = to_i64(r.repo_db_id, "repo ID")?;
    let added = insert_events(&tx, r.repo_db_id, &r.events, started_ms)?;
    let (last_success, last_attempt): (Option<i64>, Option<i64>) = tx
        .query_row(
            "SELECT last_success_ms, last_attempt_ms FROM event_sync WHERE repo_db_id = ?1",
            [repo],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read event sync", e))?
        .unwrap_or_default();
    if last_success.is_some_and(|last| clock_stepped(started_ms, last)) {
        tracing::warn!("the clock stepped back: this event sync counts as the newest");
    }
    if last_success.is_some_and(|last| older(started_ms, last)) {
        tracing::debug!(
            repo,
            "an event sync older than the stored one: its events only"
        );
    } else {
        let newest_attempt = last_attempt.is_none_or(|last| !older(started_ms, last));
        let newest = r.events.first().map(|e| e.key.as_str());
        tx.execute(
            "INSERT INTO event_sync (repo_db_id, etag, newest_key, complete_since_ms,
               last_attempt_ms, last_success_ms, last_error, older_cursor)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, NULL, ?8)
             ON CONFLICT (repo_db_id) DO UPDATE SET
               etag = CASE WHEN ?6 THEN event_sync.etag ELSE excluded.etag END,
               newest_key = coalesce(excluded.newest_key, event_sync.newest_key),
               complete_since_ms = coalesce(excluded.complete_since_ms, event_sync.complete_since_ms),
               last_attempt_ms = max(event_sync.last_attempt_ms, excluded.last_attempt_ms),
               last_success_ms = excluded.last_success_ms,
               last_error = CASE WHEN ?9 THEN NULL ELSE event_sync.last_error END,
               older_cursor = CASE WHEN ?7 THEN excluded.older_cursor ELSE event_sync.older_cursor END",
            params![
                repo,
                r.etag,
                newest,
                r.complete_since_ms,
                started_ms,
                r.not_modified,
                r.older_cursor.is_some(),
                r.older_cursor.clone().flatten(),
                newest_attempt,
            ],
        )
        .map_err(|e| Error::cache("store event sync", e))?;
    }
    tx.commit().map_err(|e| Error::cache("commit events", e))?;
    Ok(added)
}

/// Store the first page of a repo's sync as it comes (NEX-169), so
/// the feeds show it before the other pages: the events only, in one
/// transaction, nothing of the sync's state. The whole read is stored by
/// `record_repo_events` after it; these keys are then known. Returns how
/// many were new.
pub(super) fn record_events_early(
    conn: &mut Connection,
    repo_db_id: u64,
    events: &[crate::events::EventRecord],
    started_ms: i64,
) -> Result<usize> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let added = insert_events(&tx, repo_db_id, events, started_ms)?;
    tx.commit().map_err(|e| Error::cache("commit events", e))?;
    Ok(added)
}

/// Store events once each, keyed on the host's ID, with the next
/// insertion numbers. Returns how many were new.
fn insert_events(
    tx: &rusqlite::Transaction<'_>,
    repo_db_id: u64,
    events: &[crate::events::EventRecord],
    started_ms: i64,
) -> Result<usize> {
    let repo = to_i64(repo_db_id, "repo ID")?;
    let mut added = 0;
    // The last sequence number given out: it only grows, also when events
    // are deleted (NEX-66).
    let mut seq: i64 = tx
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'event_seq'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("read the event sequence", e))?;
    {
        let mut insert = tx
            .prepare_cached(
                "INSERT INTO events (event_key, repo_db_id, kind, git_ref, before_oid, after_oid,
                   actor_login, actor_db_id, occurred_at, occurred_at_ms, fetched_at_ms, seq,
                   actor_kind)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                 ON CONFLICT (event_key) DO NOTHING",
            )
            .map_err(|e| Error::cache("prepare events", e))?;
        for e in events {
            if e.repo_db_id != repo_db_id {
                return Err(Error::Internal("an event of another repo".into()));
            }
            let stored = insert
                .execute(params![
                    e.key,
                    repo,
                    e.kind,
                    e.git_ref,
                    e.before_oid,
                    e.after_oid,
                    e.actor_login,
                    e.actor_db_id.map(|id| to_i64(id, "actor ID")).transpose()?,
                    e.occurred_at,
                    e.occurred_at_ms,
                    started_ms,
                    seq + 1,
                    kind_param(e.actor_login.as_deref(), e.actor_kind),
                ])
                .map_err(|err| Error::cache(format!("store event {}", e.key), err))?;
            seq += stored as i64;
            added += stored;
        }
    }
    tx.execute(
        "UPDATE meta SET value = CAST(?1 AS TEXT) WHERE key = 'event_seq'",
        [seq],
    )
    .map_err(|e| Error::cache("store the event sequence", e))?;
    Ok(added)
}

/// Store a read of one repo's older events in one transaction (NEX-162):
/// the events, then how far the history reaches and where the next read
/// goes on. The state moves only if it is still the one the read started
/// from; else another sync changed it, and its own state stays. Returns
/// whether the state moved.
pub(super) fn record_older_events(
    conn: &mut Connection,
    o: &crate::events::OlderEvents,
    started_ms: i64,
) -> Result<bool> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    insert_events(&tx, o.repo_db_id, &o.events, started_ms)?;
    let moved = tx
        .execute(
            "UPDATE event_sync SET
               complete_since_ms = min(complete_since_ms, ?2), older_cursor = ?3
             WHERE repo_db_id = ?1 AND complete_since_ms = ?4 AND older_cursor IS ?5",
            params![
                to_i64(o.repo_db_id, "repo ID")?,
                o.complete_since_ms,
                o.cursor,
                o.from_complete_ms,
                o.from_cursor
            ],
        )
        .map_err(|e| Error::cache("store the event history", e))?;
    tx.commit().map_err(|e| Error::cache("commit events", e))?;
    Ok(moved > 0)
}

/// Record that these repos are in my world now.
pub(super) fn mark_world(conn: &mut Connection, repos: &[u64], now_ms: i64) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    for id in repos {
        mark_in_world(&tx, *id, now_ms)?;
    }
    tx.commit().map_err(|e| Error::cache("commit world", e))
}

/// One repo of my world, inside the caller's transaction.
fn mark_in_world(tx: &Connection, repo_db_id: u64, now_ms: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO world (repo_db_id, last_in_world_ms) VALUES (?1, ?2)
         ON CONFLICT (repo_db_id) DO UPDATE SET
           last_in_world_ms = max(world.last_in_world_ms, excluded.last_in_world_ms)",
        params![to_i64(repo_db_id, "repo ID")?, now_ms],
    )
    .map_err(|e| Error::cache("mark world", e))?;
    Ok(())
}

/// A failed event sync: the stored events and their state stay. A
/// failure older than the last success or attempt (`older`) is old news
/// and changes nothing (#417).
pub(super) fn record_events_failure(
    conn: &Connection,
    repo_db_id: u64,
    started_ms: i64,
    error: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO event_sync (repo_db_id, last_attempt_ms, last_error) VALUES (?1, ?2, ?3)
         ON CONFLICT (repo_db_id) DO UPDATE SET
           last_attempt_ms = max(event_sync.last_attempt_ms, excluded.last_attempt_ms),
           last_error = excluded.last_error
         -- A stored time more than a clock step ahead means the clock
         -- went back, and this failure is the newer news (NEX-117).
         WHERE NOT (excluded.last_attempt_ms < coalesce(event_sync.last_success_ms, 0)
                    AND coalesce(event_sync.last_success_ms, 0)
                        - excluded.last_attempt_ms <= ?4)
           AND NOT (excluded.last_attempt_ms < event_sync.last_attempt_ms
                    AND event_sync.last_attempt_ms - excluded.last_attempt_ms <= ?4)",
        params![
            to_i64(repo_db_id, "repo ID")?,
            started_ms,
            error,
            CLOCK_STEP_MS
        ],
    )
    .map_err(|e| Error::cache("store event sync failure", e))?;
    Ok(())
}

/// What one world sync learned of the `[changes] repos` (NEX-312), in
/// one transaction. `config` is the whole list: a stored name not in it
/// goes. A name in `found` goes. A name in `not_found` is stored with
/// the time its lookup started; an older check never replaces a newer
/// one. A name whose lookup failed another way keeps what is stored.
pub(super) fn record_config_lookups(
    conn: &mut Connection,
    config: &[String],
    found: &[String],
    not_found: &[(String, i64)],
) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let stored: Vec<String> = {
        let mut stmt = tx
            .prepare("SELECT full_name FROM config_repos_not_found")
            .map_err(|e| Error::cache("read the config repos not found", e))?;
        stmt.query_map([], |r| r.get(0))
            .and_then(Iterator::collect)
            .map_err(|e| Error::cache("read the config repos not found", e))?
    };
    let has = |names: &[String], n: &str| names.iter().any(|c| c.eq_ignore_ascii_case(n));
    for name in stored.iter().filter(|n| !has(config, n) || has(found, n)) {
        tx.execute(
            "DELETE FROM config_repos_not_found WHERE full_name = ?1",
            [name],
        )
        .map_err(|e| Error::cache("forget a config repo not found", e))?;
    }
    for (name, at_ms) in not_found {
        tx.execute(
            "INSERT INTO config_repos_not_found (full_name, checked_at_ms) VALUES (?1, ?2)
             ON CONFLICT (full_name) DO UPDATE SET
               full_name = excluded.full_name, checked_at_ms = excluded.checked_at_ms
             WHERE excluded.checked_at_ms >= config_repos_not_found.checked_at_ms
                OR config_repos_not_found.checked_at_ms > excluded.checked_at_ms + ?3",
            params![name, at_ms, CLOCK_STEP_MS],
        )
        .map_err(|e| Error::cache("store a config repo not found", e))?;
    }
    tx.commit()
        .map_err(|e| Error::cache("commit the config repos not found", e))
}

/// Store a repo seen outside a PR.
pub(super) fn record_repo(conn: &Connection, repo: &RepoRecord, started_ms: i64) -> Result<()> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| Error::cache("begin write", e))?;
    upsert_repo(&tx, repo, started_ms)?;
    tx.commit().map_err(|e| Error::cache("commit repo", e))?;
    Ok(())
}

/// Store a `[changes] repos` entry that a lookup found, and mark it in my
/// world, in one transaction (NEX-353). A repo row with no PR, event or
/// world row goes at the next prune: on a first run the daily prune ran
/// between the two writes, and the world mark then failed.
pub(super) fn record_config_repo(
    conn: &mut Connection,
    asked: &str,
    repo: &RepoRecord,
    started_ms: i64,
    now_ms: i64,
) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    upsert_repo(&tx, repo, started_ms)?;
    if !asked.eq_ignore_ascii_case(&repo.full_name) {
        record_name(&tx, asked, repo.db_id, started_ms)?;
    }
    mark_in_world(&tx, repo.db_id, now_ms)?;
    tx.commit().map_err(|e| Error::cache("commit repo", e))
}

/// A repo's name and visibility as the host says them now. The same as
/// the stored ones: nothing is written.
pub(super) fn record_repo_now(
    conn: &mut Connection,
    repo_db_id: u64,
    now: crate::landed::RepoNow,
    started_ms: i64,
) -> Result<()> {
    let stored: Option<(String, String, bool)> = conn
        .query_row(
            "SELECT node_id, full_name, is_private FROM repos WHERE repo_db_id = ?1",
            [to_i64(repo_db_id, "repo ID")?],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read a repo's name", e))?;
    let Some((node_id, full_name, is_private)) = stored else {
        return Ok(());
    };
    if full_name == now.full_name && is_private == now.is_private {
        return Ok(());
    }
    let repo = RepoRecord {
        db_id: repo_db_id,
        node_id,
        full_name: now.full_name,
        is_private: now.is_private,
    };
    record_repo(conn, &repo, started_ms)
}

/// A repo and its name, inside the caller's transaction.
pub(super) fn upsert_repo(tx: &Connection, repo: &RepoRecord, started_ms: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO repos (repo_db_id, node_id, full_name, is_private, fetched_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (repo_db_id) DO UPDATE SET
           node_id = excluded.node_id, full_name = excluded.full_name,
           is_private = excluded.is_private, fetched_at_ms = excluded.fetched_at_ms
         WHERE excluded.fetched_at_ms >= repos.fetched_at_ms
            OR repos.fetched_at_ms > excluded.fetched_at_ms + ?6",
        params![
            to_i64(repo.db_id, "repo ID")?,
            repo.node_id,
            repo.full_name,
            repo.is_private,
            started_ms,
            CLOCK_STEP_MS
        ],
    )
    .map_err(|e| Error::cache(format!("store repo {}", repo.db_id), e))?;
    record_name(tx, &repo.full_name, repo.db_id, started_ms)
}

/// A name that the host answers with this repo, now or before a rename: it
/// still finds the repo (ADR 0006, NEX-53).
pub(super) fn record_name(
    conn: &Connection,
    full_name: &str,
    repo_db_id: u64,
    started_ms: i64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO repo_names (full_name, repo_db_id, first_seen_ms, last_seen_ms)
         VALUES (?1, ?2, ?3, ?3)
         ON CONFLICT (full_name, repo_db_id) DO UPDATE SET
           first_seen_ms = min(first_seen_ms, excluded.first_seen_ms),
           last_seen_ms = max(last_seen_ms, excluded.last_seen_ms)",
        params![full_name, to_i64(repo_db_id, "repo ID")?, started_ms],
    )
    .map_err(|e| Error::cache(format!("store the name of repo {repo_db_id}"), e))?;
    Ok(())
}

/// What reviewers said, as `pull_requests` stores it (NEX-151): whether
/// the answer asked, the approvals and change requests (NULL: the answer
/// could not say), and those by bots (NEX-237; NULL: not known).
type OpinionParams = (bool, Option<i64>, Option<i64>, Option<i64>, Option<i64>);

fn opinion_params(details: Option<&PrDetails>) -> Result<OpinionParams> {
    let Some(asked) = details.and_then(|d| d.opinions) else {
        return Ok((false, None, None, None, None));
    };
    let bots = asked.and_then(|o| o.bots);
    Ok((
        true,
        asked.map(|o| to_i64(o.approved, "approvals")).transpose()?,
        asked
            .map(|o| to_i64(o.changes_requested, "change requests"))
            .transpose()?,
        bots.map(|b| to_i64(b.approved, "bot approvals"))
            .transpose()?,
        bots.map(|b| to_i64(b.changes_requested, "bot change requests"))
            .transpose()?,
    ))
}

/// An author's kind as the cache stores it (NEX-237): NULL when not
/// known, or with no account.
fn kind_param(login: Option<&str>, kind: gic_proto::AuthorKind) -> Option<&'static str> {
    match kind {
        gic_proto::AuthorKind::Unknown => None,
        _ if login.is_none() => None,
        k => Some(k.as_str()),
    }
}

fn my_review_params(details: Option<&PrDetails>) -> (bool, Option<&str>, Option<i64>) {
    match details {
        Some(PrDetails {
            my_review: Some(mine),
            ..
        }) => (
            true,
            mine.as_ref().map(|r| r.commit_oid.as_str()),
            mine.as_ref().map(|r| r.submitted_at_ms),
        ),
        _ => (false, None, None),
    }
}

pub(super) fn mark_opened(conn: &Connection, host: &Host, id: &PrId, now_ms: i64) -> Result<()> {
    if &id.host != host {
        return Err(Error::Internal("a PR of another host".into()));
    }
    conn.execute(
        "UPDATE pull_requests SET last_opened_ms = ?3 WHERE repo_db_id = ?1 AND number = ?2",
        params![
            to_i64(id.repo_db_id, "repo ID")?,
            to_i64(id.number, "PR number")?,
            now_ms
        ],
    )
    .map_err(|e| Error::cache("mark opened", e))?;
    Ok(())
}

/// How long the change log keeps an event, and a change that no pass saw
/// (ADR 0036).
pub const LOG_KEPT_MS: i64 = 90 * 24 * 60 * 60 * 1000;

/// The followed PRs whose detail the world sync reads again (#928,
/// `follow.md`, section 2), claimed for that read in one IMMEDIATE
/// transaction: open, followed and not muted, not claimed within the
/// detail's limit (`standing::DETAIL_OLD_MS`), so a read that failed
/// waits too, and either
/// - no list read saw it within that limit (a section that keeps failing
///   refreshes nothing), with no detail or one past that limit; or
/// - a list read saw it within that limit and says auto-merge is on for
///   its head, with no detail of that head within the limit (#948): the
///   list keeps it at `queue`, but whether GitHub holds it comes only
///   from such a detail;
/// - or a read of its state alone found it closed or merged after its
///   detail was read (the Follow soak, 2026-12-11 and 12-19): only a
///   detail says when it closed, or when it merged into a branch that is
///   not the default (no landing dates that), and the log waits for that
///   time, so a PR that no list reads never told `closed` or `merged`.
///   Once: the detail read then is newer.
///
/// A closed or merged one goes first: its end is news. Then the first
/// kind: a list reads none of its facts, while the second has the list's and lacks only its track. In each kind, the
/// least recently read or tried first. At most `per_sync`, and at most
/// `per_hour` claims in the last hour over both kinds, counted over every
/// process: each claim stores its time on the row (`follow_read_ms`).
/// Each PR with its node ID.
pub(super) fn claim_follow_details(
    conn: &mut Connection,
    host: &Host,
    login: &str,
    choices: &crate::follows::Choices,
    now_ms: i64,
    per_sync: usize,
    per_hour: usize,
) -> Result<Vec<(PrId, String)>> {
    let ids = super::read::followed_pr_ids(conn, host, login, choices, now_ms)?;
    // Most syncs find none due: a read first keeps them off the write lock.
    // The transaction asks again, so two processes never claim one PR.
    if follow_details_due(conn, &ids, now_ms, per_sync, per_hour)?.is_empty() {
        return Ok(Vec::new());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin the claim of followed details", e))?;
    let rows = follow_details_due(&tx, &ids, now_ms, per_sync, per_hour)?;
    let mut claimed = Vec::with_capacity(rows.len());
    for (pk, repo_db_id, number, node_id) in rows {
        execute_cached(
            &tx,
            "UPDATE pull_requests SET follow_read_ms = ?2 WHERE pk = ?1",
            params![pk, now_ms],
        )
        .map_err(|e| Error::cache("claim a followed PR's detail", e))?;
        let n = |v: i64| u64::try_from(v).map_err(|_| Error::Internal("a negative PR key".into()));
        let id = PrId {
            host: host.clone(),
            repo_db_id: n(repo_db_id)?,
            number: n(number)?,
        };
        claimed.push((id, node_id));
    }
    tx.commit()
        .map_err(|e| Error::cache("end the claim of followed details", e))?;
    Ok(claimed)
}

/// The claims of followed details between two times: each world sync
/// counts them. The partial index `pr_follow_read` (step 106) holds only
/// the claimed rows, so the count reads no other.
pub(super) const FOLLOW_CLAIMS_SQL: &str = "SELECT count(*) FROM pull_requests
     WHERE follow_read_ms > ?1 AND follow_read_ms <= ?2";

/// Of `ids`, the PRs due for a detail read, as `claim_follow_details`
/// says, at most the room its caps leave: pk, repo ID, number, node ID.
fn follow_details_due(
    conn: &Connection,
    ids: &[PrId],
    now_ms: i64,
    per_sync: usize,
    per_hour: usize,
) -> Result<Vec<(i64, i64, i64, String)>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let limit = now_ms - crate::standing::DETAIL_OLD_MS;
    // A time far ahead is from before a clock step (NEX-91).
    let ahead = now_ms + CLOCK_STEP_MS;
    let used: i64 = conn
        .prepare_cached(FOLLOW_CLAIMS_SQL)
        .and_then(|mut s| s.query_row(params![limit, ahead], |r| r.get(0)))
        .map_err(|e| Error::cache("count the claims of followed details", e))?;
    let used = usize::try_from(used).unwrap_or(usize::MAX);
    let room = per_hour.saturating_sub(used).min(per_sync);
    if room == 0 {
        return Ok(Vec::new());
    }
    let keys: Vec<(u64, u64)> = ids.iter().map(|id| (id.repo_db_id, id.number)).collect();
    let keys = serde_json::to_string(&keys).expect("integers serialize");
    conn.prepare_cached(
        "WITH f AS (
           SELECT p.pk, p.repo_db_id, p.number, p.node_id, p.state, p.head_sha,
                  p.auto_merge, p.auto_merge_head, p.follow_read_ms, p.state_read_ms,
                  d.fetched_at_ms AS detail_ms, d.head_oid AS detail_head,
                  EXISTS (SELECT 1 FROM section_members m
                          WHERE m.pr_pk = p.pk
                            AND m.last_seen_ms > ?2 AND m.last_seen_ms <= ?3) AS listed
           FROM json_each(?1) j
           CROSS JOIN pull_requests p
             ON p.repo_db_id = j.value ->> 0 AND p.number = j.value ->> 1
           LEFT JOIN pr_detail_state d ON d.pr_pk = p.pk
         )
         SELECT pk, repo_db_id, number, node_id FROM f
         WHERE (follow_read_ms IS NULL OR follow_read_ms <= ?2 OR follow_read_ms > ?3)
           AND CASE WHEN state IN ('closed', 'merged')
                 THEN state_read_ms IS NOT NULL
                      AND (detail_ms IS NULL OR detail_ms < state_read_ms)
                 WHEN state <> 'open' THEN 0
                 WHEN listed
                 THEN auto_merge = 'on' AND auto_merge_head = head_sha
                      AND (detail_head IS NOT head_sha
                           OR detail_ms <= ?2 OR detail_ms > ?3)
                 ELSE detail_ms IS NULL OR detail_ms <= ?2 OR detail_ms > ?3
               END
         ORDER BY state = 'open', listed, max(coalesce(detail_ms, 0), coalesce(follow_read_ms, 0)), pk
         LIMIT ?4",
    )
    .and_then(|mut s| {
        s.query_map(
            params![keys, limit, ahead, i64::try_from(room).unwrap_or(i64::MAX)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?
        .collect()
    })
    .map_err(|e| Error::cache("read the followed PRs to read again", e))
}

/// The followed issues that the world sync may claim for a read of their
/// closing PRs again (#900): followed, not muted and not ended
/// (`read::followed_issue_ids`), with how each is followed. Empty when
/// none is due or the caps leave no room, so most syncs take no write
/// lock. A read only: the reader thread runs it, and
/// `claim_follow_issues` asks again in its own transaction.
pub(super) fn follow_issues_to_claim(
    conn: &Connection,
    host: &Host,
    login: &str,
    choices: &crate::follows::Choices,
    now_ms: i64,
    per_sync: usize,
    per_hour: usize,
) -> Result<Vec<(gic_proto::IssueId, crate::standing::Follow)>> {
    // With the hour's claims used, no row is probed.
    if follow_issue_room(conn, now_ms, per_sync, per_hour)? == 0 {
        return Ok(Vec::new());
    }
    let ids = super::read::followed_issue_ids(conn, host, login, choices, now_ms)?;
    if follow_issues_due(conn, &ids, now_ms, 1)?.is_empty() {
        return Ok(Vec::new());
    }
    Ok(ids)
}

/// Of `ids` (`follow_issues_to_claim`), the followed issues whose closing
/// PRs the world sync reads again (#900, `follow.md`, section 2), claimed
/// for that read in one IMMEDIATE transaction: stored where they live now
/// (not `moved_to`), whose closing PRs no read stored within
/// `events::FOLLOW_ISSUE_EVERY_MS` (an issue tab, `:next`, the issue
/// view, or this read), and not claimed within it, so a read that failed
/// waits too. The least recently read or tried first. At most `per_sync`,
/// and at most `per_hour` claims in the last hour, counted over every
/// process: each claim stores its time on the row (`follow_read_ms`).
/// The transaction asks again all that the claim rests on, so two
/// processes never claim one issue, the caps hold, and an issue whose row
/// ended since `ids` were read is left out.
pub(super) fn claim_follow_issues(
    conn: &mut Connection,
    host: &Host,
    ids: &[(gic_proto::IssueId, crate::standing::Follow)],
    now_ms: i64,
    per_sync: usize,
    per_hour: usize,
) -> Result<Vec<gic_proto::IssueId>> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin the claim of followed issues", e))?;
    let room = follow_issue_room(&tx, now_ms, per_sync, per_hour)?;
    let rows = match room {
        0 => Vec::new(),
        _ => follow_issues_due(&tx, ids, now_ms, ids.len())?,
    };
    let mut row_facts = super::read::RowFacts::default();
    let mut claimed = Vec::with_capacity(room.min(rows.len()));
    for (pk, at) in rows {
        if claimed.len() == room {
            break;
        }
        let Some((id, follow)) = ids.get(at).cloned() else {
            continue;
        };
        if super::read::issue_ended(&tx, host, id.clone(), follow, now_ms, &mut row_facts)? {
            continue;
        }
        execute_cached(
            &tx,
            "UPDATE issues SET follow_read_ms = ?2 WHERE pk = ?1",
            params![pk, now_ms],
        )
        .map_err(|e| Error::cache("claim a followed issue's read", e))?;
        claimed.push(id);
    }
    tx.commit()
        .map_err(|e| Error::cache("end the claim of followed issues", e))?;
    Ok(claimed)
}

/// The claims of followed issues between two times: each world sync
/// counts them. The partial index `issue_follow_read` (step 107) holds
/// only the claimed rows, so the count reads no other.
pub(super) const FOLLOW_ISSUE_CLAIMS_SQL: &str = "SELECT count(*) FROM issues
     WHERE follow_read_ms > ?1 AND follow_read_ms <= ?2";

/// How many followed issues one world sync may claim now: at most
/// `per_sync`, and `per_hour` less the claims of the last hour.
fn follow_issue_room(
    conn: &Connection,
    now_ms: i64,
    per_sync: usize,
    per_hour: usize,
) -> Result<usize> {
    let limit = now_ms - crate::events::FOLLOW_ISSUE_EVERY_MS;
    // A time far ahead is from before a clock step (NEX-91).
    let ahead = now_ms + CLOCK_STEP_MS;
    let used: i64 = conn
        .prepare_cached(FOLLOW_ISSUE_CLAIMS_SQL)
        .and_then(|mut s| s.query_row(params![limit, ahead], |r| r.get(0)))
        .map_err(|e| Error::cache("count the claims of followed issues", e))?;
    let used = usize::try_from(used).unwrap_or(usize::MAX);
    Ok(per_hour.saturating_sub(used).min(per_sync))
}

/// Of `ids`, the issues due for a read, as `claim_follow_issues` says,
/// the least recently read or tried first, at most `limit`: pk, and the
/// issue's index in `ids`.
fn follow_issues_due(
    conn: &Connection,
    ids: &[(gic_proto::IssueId, crate::standing::Follow)],
    now_ms: i64,
    limit: usize,
) -> Result<Vec<(i64, usize)>> {
    if ids.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let since = now_ms - crate::events::FOLLOW_ISSUE_EVERY_MS;
    // A time far ahead is from before a clock step (NEX-91).
    let ahead = now_ms + CLOCK_STEP_MS;
    let keys: Vec<(u64, u64)> = (ids.iter())
        .map(|(id, _)| (id.repo_db_id, id.number))
        .collect();
    let keys = serde_json::to_string(&keys).expect("integers serialize");
    conn.prepare_cached(
        "SELECT i.pk, j.key
         FROM json_each(?1) j
         CROSS JOIN issues i
           ON i.repo_db_id = j.value ->> 0 AND i.number = j.value ->> 1
         WHERE i.moved_to IS NULL
           AND (i.follow_read_ms IS NULL OR i.follow_read_ms <= ?2 OR i.follow_read_ms > ?3)
           AND (i.fixes_at_ms IS NULL OR i.fixes_at_ms <= ?2 OR i.fixes_at_ms > ?3)
         ORDER BY max(coalesce(i.fixes_at_ms, 0), coalesce(i.follow_read_ms, 0)), i.pk
         LIMIT ?4",
    )
    .and_then(|mut s| {
        s.query_map(
            params![keys, since, ahead, i64::try_from(limit).unwrap_or(i64::MAX)],
            |r| {
                let at: i64 = r.get(1)?;
                Ok((r.get(0)?, usize::try_from(at).unwrap_or(usize::MAX)))
            },
        )?
        .collect()
    })
    .map_err(|e| Error::cache("read the followed issues to read again", e))
}

/// How long a change's unchanged standing goes unwritten: a pass rewrites
/// it only when it changed, or after this (its `passed_ms`, which the
/// prune reads).
const LOG_PASSED_EVERY_MS: i64 = 24 * 60 * 60 * 1000;

/// The log's pass (NEX-438, ADR 0036, `follow.md`, section 3): one
/// IMMEDIATE transaction on the write path, never the reader nor the
/// session's loop. It reads what is followed and each change's facts
/// (`read::followed_in`), stores each fact no pass stored before, and each
/// change's standing. The first pass of a change is its baseline: its facts
/// are silent. So is the first pass after one that did not find it (it
/// was muted, unfollowed, or past the read cap of twice the limit, left
/// unread: `gone_ms`; a row the limit holds out after it was read is
/// found): what moved while the log did not look is no news. A fact with a host time before the
/// change's log began is silent too, and so is one with no host time about
/// a PR the change has no event about yet (an issue's fix that moved). A
/// review decision is an event when it changes from the one stored; the
/// first one known after the baseline is silent. A prerelease the log
/// told as `released` (the rule before #904) is silent, and so is a
/// stable release out before the log took the rule (`prereleases_from_ms`)
/// when the log told an older prerelease of it as `released` then. `(key, pr, kind, subject)` is unique:
/// the same facts twice, or two processes at once, store one event. A
/// pass stores its events in the order of their host times, those with
/// none last.
pub(super) fn follow_pass(
    conn: &mut Connection,
    host: &Host,
    login: &str,
    choices: &crate::follows::Choices,
    now_ms: i64,
) -> Result<crate::follow_log::Pass> {
    use crate::follow_log::{
        Fact, standing_json, stored_ci_unknown, stored_decision, stored_landing_known,
    };
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin the log's pass", e))?;
    let mut found = Vec::new();
    super::read::followed_in(&tx, host, login, choices, now_ms, &mut found)?;
    let mut pass = crate::follow_log::Pass::default();
    {
        let e = |what: &'static str| move |e| Error::cache(what, e);
        let mut log_of = tx
            .prepare_cached(
                "SELECT began_ms, standing_json, gone_ms IS NOT NULL FROM changes WHERE key = ?1",
            )
            .map_err(e("prepare a change's log"))?;
        let mut about = tx
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM change_events WHERE key = ?1 AND pr = ?2)",
            )
            .map_err(e("prepare a change's log"))?;
        let mut begin = tx
            .prepare_cached(
                "INSERT INTO changes (key, began_ms, passed_ms, standing_json)
                 VALUES (?1, ?2, ?2, ?3)
                 ON CONFLICT (key) DO UPDATE SET
                   began_ms = ?2, passed_ms = ?2, standing_json = ?3, gone_ms = NULL",
            )
            .map_err(e("prepare a change's log"))?;
        // Unchanged and written in the last day: no write.
        let mut passed = tx
            .prepare_cached(
                "UPDATE changes SET passed_ms = max(passed_ms, ?2), standing_json = ?3
                 WHERE key = ?1 AND (standing_json IS NOT ?3 OR passed_ms < ?4)",
            )
            .map_err(e("prepare a change's log"))?;
        // The log's `released` events of a PR: subject, and stored before
        // the log took the prerelease rule (#904).
        let mut released = tx
            .prepare_cached(
                "SELECT subject, seen_ms < ?3 FROM change_events
                 WHERE key = ?1 AND pr = ?2 AND kind = 'released'",
            )
            .map_err(e("prepare a change's log"))?;
        // The log's `prereleased` events of a PR: their tags (#949).
        let mut prereleased = tx
            .prepare_cached(
                "SELECT subject FROM change_events
                 WHERE key = ?1 AND pr = ?2 AND kind = 'prereleased'",
            )
            .map_err(e("prepare a change's log"))?;
        // When this cache took the prerelease rule; `None`: it held no
        // `released` event then (schema step 103).
        let rule_from: Option<i64> = tx
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'prereleases_from_ms'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(e("read when the prerelease rule began"))?;
        let mut event = tx
            .prepare_cached(
                "INSERT INTO change_events (key, pr, kind, subject, host_ms, seen_ms, silent)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (key, pr, kind, subject) DO NOTHING",
            )
            .map_err(e("prepare an event"))?;
        // (key, the PR it is about, the fact, silent).
        let mut news: Vec<(String, String, Fact, bool)> = Vec::new();
        let mut keys = Vec::with_capacity(found.len());
        // An issue with no fix read: a row, no facts (review of #890). It
        // begins again when it comes back after a pass that did not find
        // it, as a change with facts does.
        let mut bare = tx
            .prepare_cached(
                "INSERT INTO changes (key, began_ms, passed_ms) VALUES (?1, ?2, ?2)
                 ON CONFLICT (key) DO UPDATE SET
                   began_ms = CASE WHEN gone_ms IS NULL THEN began_ms ELSE ?2 END,
                   passed_ms = CASE WHEN gone_ms IS NOT NULL OR passed_ms < ?3
                                    THEN ?2 ELSE passed_ms END,
                   -- Back after a pass that did not find it: no standing
                   -- of before, or a decision made meanwhile would be news
                   -- (review of #890).
                   standing_json = CASE WHEN gone_ms IS NULL THEN standing_json END,
                   gone_ms = NULL",
            )
            .map_err(e("prepare a change's log"))?;
        for (key, f) in found {
            let key = key.to_string();
            let Some(f) = f else {
                let every = now_ms - LOG_PASSED_EVERY_MS;
                bare.execute(params![key, now_ms, every])
                    .map_err(e("store an issue with no fix read"))?;
                keys.push(key);
                continue;
            };
            let log: Option<(i64, Option<String>, bool)> = log_of
                .query_row([&key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()
                .map_err(e("read a change's log"))?;
            let stored = log
                .as_ref()
                .and_then(|(_, json, _)| stored_decision(json.as_deref()));
            // A decision not known keeps the one stored.
            let decision = f.decision.or(stored);
            let json = standing_json(&f.standing, decision, f.landing.is_some());
            let landing_is_new =
                (log.as_ref()).is_some_and(|(_, json, _)| !stored_landing_known(json.as_deref()));
            let ci_was_unknown =
                (log.as_ref()).is_some_and(|(_, json, _)| stored_ci_unknown(json.as_deref()));
            let (began, baseline) = match log {
                Some((began, _, false)) => {
                    let every = now_ms - LOG_PASSED_EVERY_MS;
                    passed
                        .execute(params![key, now_ms, json, every])
                        .map_err(e("store a change's pass"))?;
                    (began, false)
                }
                // New, or back after a pass that did not find it.
                _ => {
                    begin
                        .execute(params![key, now_ms, json])
                        .map_err(e("begin a change's log"))?;
                    (now_ms, true)
                }
            };
            let pr = crate::follows::Key::Pr(f.pr.clone()).to_string();
            // A PR this change has no event about yet: an issue's fix moved
            // to it. What it knows with no host time is no news.
            let new_pr = !baseline
                && !about
                    .query_row(params![key, pr], |r| r.get::<_, bool>(0))
                    .map_err(e("read a change's log"))?;
            // `released` events stored before: the old rule called a
            // prerelease that held a change its release (#904).
            let told: Vec<(String, bool)> = if baseline || new_pr {
                Vec::new()
            } else {
                released
                    .query_map(params![key, pr, rule_from.unwrap_or(i64::MIN)], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })
                    .and_then(|rows| rows.collect())
                    .map_err(e("read a change's log"))?
            };
            // Prereleases told as `prereleased` before, when the change is
            // now released, marked (pre) (#949): its repo was not known to
            // publish only prereleases then (a list cut by its pages, or a
            // log from before #949).
            let pre_told: Vec<String> = if baseline || new_pr || !f.standing.pre_release() {
                Vec::new()
            } else {
                prereleased
                    .query_map(params![key, pr], |r| r.get(0))
                    .and_then(|rows| rows.collect())
                    .map_err(e("read a change's log"))?
            };
            let first_look =
                |fact: &Fact| f.is_first_look(fact, began, landing_is_new, ci_was_unknown);
            for fact in &f.facts {
                let mut silent =
                    baseline || fact.host_ms.map_or(new_pr, |at| at < began) || first_look(fact);
                silent |= match fact.kind {
                    // Told as `released` already: no news again.
                    crate::follow_log::Kind::Prereleased => {
                        told.iter().any(|(tag, _)| *tag == fact.subject)
                    }
                    // A stable release out before the log took the rule,
                    // after the old rule told a prerelease as released:
                    // late, and the change was told released.
                    //
                    // The prerelease of a repo of prereleases only, told as
                    // `prereleased` already: the same tag, no news again
                    // (#949, as #904 above). A stable release is news.
                    crate::follow_log::Kind::Released => {
                        (told.iter().any(|(tag, old)| *old && *tag != fact.subject)
                            && fact
                                .host_ms
                                .zip(rule_from)
                                .is_some_and(|(at, from)| at < from))
                            || pre_told.contains(&fact.subject)
                    }
                    _ => false,
                };
                news.push((key.clone(), pr.clone(), fact.clone(), silent));
            }
            let changed = (f.decision)
                .filter(|d| f.open && Some(*d) != stored)
                .and_then(|d| d.kind());
            if let Some(kind) = changed {
                // A decision first known now (the baseline knew none: its
                // review was not read) is no news either.
                let silent = baseline || stored.is_none() || new_pr;
                let fact = Fact {
                    kind,
                    subject: now_ms.to_string(),
                    host_ms: None,
                };
                news.push((key.clone(), pr.clone(), fact, silent));
            }
            keys.push(key);
        }
        // In the order of their host times; those with none last.
        news.sort_by(|a, b| {
            let at = |n: &(String, String, Fact, bool)| (n.2.host_ms.is_none(), n.2.host_ms);
            at(a)
                .cmp(&at(b))
                .then_with(|| (&a.0, &a.2).cmp(&(&b.0, &b.2)))
        });
        for (key, pr, f, silent) in news {
            let stored = event
                .execute(params![
                    key,
                    pr,
                    f.kind.as_str(),
                    f.subject,
                    f.host_ms,
                    now_ms,
                    silent
                ])
                .map_err(e("store an event"))?;
            if stored > 0 {
                if silent {
                    pass.silent += 1;
                } else {
                    pass.events += 1;
                }
            }
        }
        // What this pass did not find: its next pass is a baseline.
        let keys = serde_json::to_string(&keys).map_err(|e| Error::Internal(e.to_string()))?;
        tx.execute(
            "UPDATE changes SET gone_ms = ?1
             WHERE gone_ms IS NULL AND key NOT IN (SELECT value FROM json_each(?2))",
            params![now_ms, keys],
        )
        .map_err(e("mark the changes no pass found"))?;
        // The log's own ID, for a reader's cursor: a rebuild starts the log
        // again with a new one; a history resync, which renews the cache's
        // ID, leaves the log as it is (re-review of #866, LOW-3). And when
        // the last pass ended: what a reader's standings are as old as.
        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('change_log_id', lower(hex(randomblob(16))))
             ON CONFLICT (key) DO NOTHING",
            [],
        )
        .map_err(e("store the log's ID"))?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('change_log_passed_ms', CAST(?1 AS TEXT))
             ON CONFLICT (key) DO UPDATE SET value =
               CAST(max(CAST(meta.value AS INTEGER), CAST(excluded.value AS INTEGER)) AS TEXT)",
            [now_ms],
        )
        .map_err(e("store when the log's pass ended"))?;
    }
    tx.commit()
        .map_err(|e| Error::cache("end the log's pass", e))?;
    Ok(pass)
}

/// The log's alert mark (`meta` `change_log_alerted_seq`: the last event
/// taken, over every process), and its newest event.
fn alert_marks(conn: &Connection) -> Result<(Option<i64>, i64)> {
    conn.query_row(
        "SELECT (SELECT CAST(value AS INTEGER) FROM meta
                  WHERE key = 'change_log_alerted_seq'),
                (SELECT coalesce(max(seq), 0) FROM change_events)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .map_err(|e| Error::cache("read the log's alert mark", e))
}

/// Up to which event `take_log_news` has something to take; `None`:
/// every event is taken. Most passes store none: then no write.
pub(super) fn log_news_to(conn: &Connection) -> Result<Option<i64>> {
    let (taken, newest) = alert_marks(conn)?;
    Ok(Some(newest).filter(|n| taken.is_none_or(|t| *n > t)))
}

/// The news of the log for an alert (NEX-438, `config.md` `[alerts]`),
/// taken: the events after the mark, up to `upto`, that are not silent
/// and of a kind that can alert, in the log's order. One IMMEDIATE
/// transaction reads them and moves the mark to `upto`, so each event is
/// taken once, whatever process takes it and whenever it starts. The mark
/// lives in the cache with the log: a rebuild drops both. The first take
/// of a log finds no mark: it sets it, and takes nothing.
pub(super) fn take_log_news(
    conn: &mut Connection,
    upto: i64,
) -> Result<Vec<crate::follow_log::News>> {
    use crate::follow_log::{Kind, News};
    let e = |what: &'static str| move |e| Error::cache(what, e);
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(e("begin taking the log's news"))?;
    let (taken, _) = alert_marks(&tx)?;
    let mut news = Vec::new();
    if let Some(taken) = taken {
        let raw: Vec<(String, String, String)> = tx
            .prepare_cached(
                "SELECT key, pr, kind FROM change_events
                 WHERE seq > ?1 AND seq <= ?2 AND silent = 0
                   AND kind IN ('main_failed', 'left_queue', 'reverted', 'released')
                 ORDER BY seq",
            )
            .and_then(|mut s| {
                s.query_map([taken, upto], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect()
            })
            .map_err(e("read the log's news"))?;
        for (key, pr, kind) in raw {
            let corrupt = |what: &str, v: &str| Error::Internal(format!("stored {what}: {v:?}"));
            news.push(News {
                change: crate::follows::Key::parse(&key)
                    .ok_or_else(|| corrupt("change key", &key))?,
                pr: pr.parse().map_err(|_| corrupt("PR key", &pr))?,
                kind: Kind::parse(&kind).ok_or_else(|| corrupt("event kind", &kind))?,
            });
        }
    }
    tx.execute(
        "INSERT INTO meta (key, value) VALUES ('change_log_alerted_seq', CAST(?1 AS TEXT))
         ON CONFLICT (key) DO UPDATE SET value =
           CAST(max(CAST(meta.value AS INTEGER), CAST(excluded.value AS INTEGER)) AS TEXT)",
        [upto],
    )
    .map_err(e("store the log's alert mark"))?;
    tx.commit().map_err(e("end taking the log's news"))?;
    Ok(news)
}

pub(super) fn prune(
    conn: &mut Connection,
    now_ms: i64,
    sections: &[String],
    tabs: &[String],
) -> Result<usize> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin prune", e))?;
    let (deleted, others) = prune_in(&tx, now_ms, sections, tabs)?;
    tx.commit().map_err(|e| Error::cache("commit prune", e))?;
    after_prune(conn, deleted + others);
    if deleted == 0 {
        merge_after_prune(conn);
    }
    Ok(deleted)
}

/// Rewrite full-text indexes (FTS5 `optimize`): a deleted row leaves only
/// a delete marker, and its terms stay in older segments until then.
fn rewrite_indexes(tx: &Connection, indexes: &[&str]) -> Result<()> {
    for index in indexes {
        tx.execute(
            &format!("INSERT INTO {index} ({index}) VALUES ('optimize')"),
            [],
        )
        .map_err(|e| Error::cache("rewrite the search index", e))?;
    }
    Ok(())
}

/// Pages one step merges in an index, at most: `rewrite_indexes` in
/// bounded steps, one a day.
const MERGE_PAGES: i64 = 1_000;

/// Merge a part of full-text indexes (FTS5 `merge` with a negative count:
/// an `optimize` in steps), after a prune that deleted no PR or issue. A
/// changed title indexes its body again, and the old copy stays in older
/// segments until they are merged: with nothing to delete, an index grew
/// to 1.5 to 5 times its live size. An index in one segment is left as it
/// is. Each index in a transaction of its own: the write lock is held for
/// one index's step, not for all twelve (review of #801). An index that
/// fails does not stop the others; the first error is returned.
fn merge_indexes(conn: &mut Connection, indexes: &[&str]) -> Result<()> {
    let mut first = None;
    for index in indexes {
        if let Err(e) = merge_index(conn, index) {
            tracing::warn!("cannot merge the search index {index}: {e}");
            first.get_or_insert(e);
        }
    }
    first.map_or(Ok(()), Err)
}

fn merge_index(conn: &mut Connection, index: &str) -> Result<()> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin a merge", e))?;
    tx.execute(
        &format!("INSERT INTO {index} ({index}, rank) VALUES ('merge', ?1)"),
        [-MERGE_PAGES],
    )
    .map_err(|e| Error::cache("merge the search index", e))?;
    tx.commit().map_err(|e| Error::cache("commit a merge", e))
}

/// The merge after a committed prune. The prune stands when a merge fails
/// (another process can hold the write lock): its count is returned, and
/// the next day's prune merges again.
fn merge_after_prune(conn: &mut Connection) {
    if merge_indexes(conn, super::schema::SEARCH_INDEXES).is_err() {
        tracing::warn!("the daily merge of the search indexes did not finish");
    }
}

/// After a prune that deleted rows, empty the WAL: until then it still
/// holds the old copies of the pages, with the pruned text (NEX-83).
fn after_prune(conn: &mut Connection, deleted: usize) {
    if deleted > 0 {
        empty_wal(conn);
    }
}

thread_local! {
    /// On the writer thread: the gate the reader holds for each job
    /// (NEX-187). `empty_wal` takes it whole, so no read of this process
    /// holds a snapshot while the WAL is truncated. `None` elsewhere.
    pub(super) static WAL_GATE: std::cell::RefCell<Option<std::sync::Arc<super::WalGate>>> =
        const { std::cell::RefCell::new(None) };
}

/// Move the WAL into the file and truncate it (NEX-83). A checkpoint only
/// shrinks the WAL at its next reset, so after a big write it stays as
/// large as that write. It waits for this process's read that runs (one
/// short job), never for another process: when another process reads,
/// this returns and a later checkpoint does it; the cache thread must not
/// stall.
///
/// A truncating checkpoint holds the write lock while it copies the WAL
/// and the drive writes it out (`checkpoint_fullfsync`): 37 MB held it for
/// up to 12.6 s on a busy disk (#781). A passive one holds no lock that
/// another connection waits for; it copies first, so little is left.
pub(super) fn empty_wal(conn: &mut Connection) {
    if let Err(e) = conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(())) {
        tracing::warn!("cannot copy the WAL: {e}");
    }
    let gate = WAL_GATE.with(|g| g.borrow().clone());
    // It waits for the read that runs, never for reads that come after.
    let _whole = gate.as_ref().map(|g| g.blocking_write());
    if let Err(e) = conn.busy_timeout(std::time::Duration::ZERO) {
        tracing::warn!("cannot empty the WAL: {e}");
        return;
    }
    match conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
        r.get::<_, i64>(0)
    }) {
        Ok(0) => {}
        Ok(_) => tracing::debug!("the WAL is in use; a later checkpoint empties it"),
        Err(e) => tracing::warn!("cannot empty the WAL: {e}"),
    }
    if let Err(e) = super::wait_when_busy(conn) {
        tracing::warn!("cannot set the busy wait back: {e}");
    }
}

/// When the cache was last pruned whole, and its old events alone: keys of
/// `meta`, so every process on this cache shares them.
pub(super) const LAST_PRUNE: &str = "last_prune_ms";
pub(super) const LAST_EVENT_PRUNE: &str = "last_event_prune_ms";

/// The prune that `key` names is due: none in the last day.
pub(super) fn prune_due(conn: &Connection, key: &str, now_ms: i64) -> Result<bool> {
    let last: Option<i64> = conn
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM meta WHERE key = ?1",
            [key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("read the last prune", e))?;
    Ok(!last.is_some_and(|at| now_ms - at < PRUNE_EVERY_MS))
}

fn pruned_at(tx: &Connection, key: &str, now_ms: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO meta (key, value) VALUES (?1, CAST(?2 AS TEXT))
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![key, now_ms],
    )
    .map_err(|e| Error::cache("store the last prune", e))?;
    Ok(())
}

/// How often `prune_if_due` prunes.
const PRUNE_EVERY_MS: i64 = 24 * 60 * 60 * 1000;

/// Remove the old events if no process did in the last day: for a run that
/// syncs no section (`gic activity --sync`), which `prune_if_due` never
/// follows (#1017). Returns the events removed, or `None` when not due.
pub(super) fn prune_events_if_due(conn: &mut Connection, now_ms: i64) -> Result<Option<usize>> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin prune", e))?;
    if !prune_due(&tx, LAST_EVENT_PRUNE, now_ms)? {
        return Ok(None);
    }
    let removed = prune_events(&tx, now_ms)?;
    if removed > 0 {
        rewrite_indexes(&tx, &["landed_fts", "landed_trigram"])?;
    }
    pruned_at(&tx, LAST_EVENT_PRUNE, now_ms)?;
    tx.commit().map_err(|e| Error::cache("commit prune", e))?;
    after_prune(conn, removed);
    if removed > 0 {
        merge_after_prune(conn);
    }
    Ok(Some(removed))
}

/// Run `prune` if no process ran it in the last day (NEX-53). Returns the
/// PRs deleted, or `None` when it was not due.
pub(super) fn prune_if_due(
    conn: &mut Connection,
    now_ms: i64,
    sections: &[String],
    tabs: &[String],
) -> Result<Option<usize>> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin prune", e))?;
    if !prune_due(&tx, LAST_PRUNE, now_ms)? {
        return Ok(None);
    }
    let (deleted, others) = prune_in(&tx, now_ms, sections, tabs)?;
    pruned_at(&tx, LAST_PRUNE, now_ms)?;
    pruned_at(&tx, LAST_EVENT_PRUNE, now_ms)?;
    tx.commit().map_err(|e| Error::cache("commit prune", e))?;
    after_prune(conn, deleted + others);
    if deleted == 0 {
        merge_after_prune(conn);
    }
    Ok(Some(deleted))
}

/// The PRs and issues that the change log holds as followed (#867), as JSON
/// arrays of `[repo_db_id, number]` for the prune: each change the last
/// pass found (`gone_ms IS NULL`), and of an issue, the PRs its events are
/// about (its fix, also one it had before). A row that no pass found is
/// not in them: the log is all the prune knows of the follow file.
fn followed_rows(tx: &Connection) -> Result<(String, String)> {
    let mut stmt = tx
        .prepare_cached(
            "SELECT key FROM changes WHERE gone_ms IS NULL
             UNION
             SELECT e.pr FROM change_events e JOIN changes c ON c.key = e.key
              WHERE c.gone_ms IS NULL",
        )
        .map_err(|e| Error::cache("prepare the followed rows", e))?;
    let keys = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| Error::cache("read the followed rows", e))?;
    let (mut prs, mut issues) = (Vec::new(), Vec::new());
    for key in keys {
        let key = key.map_err(|e| Error::cache("read a followed row", e))?;
        match crate::follows::Key::parse(&key) {
            Some(crate::follows::Key::Pr(id)) => prs.push([id.repo_db_id, id.number]),
            Some(crate::follows::Key::Issue(id)) => issues.push([id.repo_db_id, id.number]),
            None => {}
        }
    }
    let json = |rows: Vec<[u64; 2]>| serde_json::to_string(&rows).expect("numbers serialize");
    Ok((json(prs), json(issues)))
}

/// Remove the events older than `events::RETENTION`, with what hangs on
/// them; how many. A daily prune does it, never a repo's sync: once
/// a cache is 90 days old some event ages out at nearly each sync, and each
/// time the search indexes were written again (96 to 190 ms and 12 to
/// 20 MB of WAL under the write lock, #1017). So an event goes up to a day
/// late. The caller rewrites the landed search indexes: the headlines of
/// the removed landings leave them too (NEX-83, NEX-32).
fn prune_events(tx: &Connection, now_ms: i64) -> Result<usize> {
    let oldest = now_ms - crate::events::RETENTION.as_millis() as i64;
    // An agent's cursor below the highest sequence removed may miss
    // events: it is gone (NEX-62).
    tx.execute(
        "INSERT INTO meta (key, value)
           SELECT 'events_gone_seq', CAST(max(seq) AS TEXT) FROM events
           WHERE occurred_at_ms < ?1 HAVING max(seq) IS NOT NULL
         ON CONFLICT (key) DO UPDATE SET value =
           CAST(max(CAST(meta.value AS INTEGER), CAST(excluded.value AS INTEGER)) AS TEXT)",
        [oldest],
    )
    .map_err(|e| Error::cache("record removed events", e))?;
    let removed = tx
        .execute("DELETE FROM events WHERE occurred_at_ms < ?1", [oldest])
        .map_err(|e| Error::cache("remove old events", e))?;
    // The store no longer holds what it removed: a repo's history is
    // whole only from the limit on (NEX-233 reads it for push
    // boundaries).
    tx.execute(
        "UPDATE event_sync SET complete_since_ms = ?1 WHERE complete_since_ms < ?1",
        [oldest],
    )
    .map_err(|e| Error::cache("move history starts", e))?;
    if removed > 0 {
        // Their landed commits went with them (ON DELETE CASCADE), and the
        // closing links and strikes of PRs no landed commit
        // names now (#613).
        for table in ["landed_pr_closes", "landed_pr_closes_failed"] {
            tx.execute(
                &format!(
                    "DELETE FROM {table} WHERE (repo_db_id, pr_number) NOT IN
                       (SELECT repo_db_id, pr_number FROM landed_commits
                        WHERE pr_number IS NOT NULL)"
                ),
                [],
            )
            .map_err(|e| Error::cache("prune landed PR closing links", e))?;
        }
    }
    Ok(removed)
}

/// Returns the PRs deleted, and the other rows with host text deleted
/// (commit files, NEX-33, and old events): either makes the WAL hold
/// pruned text.
fn prune_in(
    tx: &rusqlite::Transaction<'_>,
    now_ms: i64,
    sections: &[String],
    tabs: &[String],
) -> Result<(usize, usize)> {
    let cutoff = now_ms - RETENTION_MS;
    // Sections no longer configured (removed, or their query changed: the
    // key is the query) leave first, so their PRs age out below and their
    // repos leave my world (NEX-36). Never with no sections known: that
    // would drop every member.
    if !sections.is_empty() {
        let keys = serde_json::to_string(sections).expect("strings serialize");
        tx.execute(
            "DELETE FROM section_members
             WHERE section_key NOT IN (SELECT value FROM json_each(?1))",
            [&keys],
        )
        .map_err(|e| Error::cache("forget removed sections", e))?;
        tx.execute(
            "DELETE FROM sync_state WHERE scope LIKE 'section:%'
               AND substr(scope, 9) NOT IN (SELECT value FROM json_each(?1))",
            [&keys],
        )
        .map_err(|e| Error::cache("forget removed sections' sync", e))?;
    }
    // Issue tabs no longer configured, the same way (#645).
    if !tabs.is_empty() {
        super::issues::forget_tabs(tx, tabs)?;
    }
    // The log keeps a change 90 days after its last pass (ADR 0036), and
    // its events with it (ON DELETE CASCADE). The events of a change still
    // followed stay: a fact pruned would be found again, as news.
    let kept = now_ms - LOG_KEPT_MS;
    // A reader's cursor below the highest event removed may miss one: it
    // is gone (`cursor_gone`), as the activity's (NEX-62).
    tx.execute(
        "INSERT INTO meta (key, value)
           SELECT 'change_events_gone_seq', CAST(max(seq) AS TEXT) FROM change_events
           WHERE key IN (SELECT key FROM changes WHERE passed_ms < ?1)
           HAVING max(seq) IS NOT NULL
         ON CONFLICT (key) DO UPDATE SET value =
           CAST(max(CAST(meta.value AS INTEGER), CAST(excluded.value AS INTEGER)) AS TEXT)",
        [kept],
    )
    .map_err(|e| Error::cache("record removed log events", e))?;
    tx.execute("DELETE FROM changes WHERE passed_ms < ?1", [kept])
        .map_err(|e| Error::cache("prune the followed changes", e))?;
    // A repo leaves my world `STAY` after its last PR left my sections.
    tx.execute(
        "DELETE FROM world WHERE last_in_world_ms < ?1",
        [now_ms - crate::events::STAY.as_millis() as i64],
    )
    .map_err(|e| Error::cache("prune the world", e))?;
    // What the log holds as followed stays, with its detail and landing,
    // or Following would show it as "title not read" (#867).
    let (followed_prs, followed_issues) = followed_rows(tx)?;
    let deleted = tx
        .execute(
            "DELETE FROM pull_requests
             WHERE pk NOT IN (SELECT pr_pk FROM section_members)
               AND max(fetched_at_ms, coalesce(last_opened_ms, 0)) < ?1
               AND (repo_db_id, number) NOT IN
                   (SELECT f.value ->> 0, f.value ->> 1 FROM json_each(?2) f)",
            params![cutoff, followed_prs],
        )
        .map_err(|e| Error::cache("prune pull requests", e))?;
    // Issues in no tab leave as PRs do (NEX-421), with their bodies,
    // fixes, comments and search terms.
    let deleted = deleted
        + tx.execute(
            "DELETE FROM issues
             WHERE pk NOT IN (SELECT issue_pk FROM issue_members)
               AND max(fetched_at_ms, coalesce(last_opened_ms, 0)) < ?1
               -- A decision not sent, or that may have gone out, keeps its
               -- row: the Triage tab shows it (review of #655).
               AND NOT EXISTS (SELECT 1 FROM issue_triage d
                               WHERE d.kind IN ('staged', 'sending')
                                 AND d.issue_id GLOB '*:' || repo_db_id || ':' || number)
               -- A followed issue stays, as a followed PR does (#867).
               AND (repo_db_id, number) NOT IN
                   (SELECT f.value ->> 0, f.value ->> 1 FROM json_each(?2) f)",
            params![cutoff, followed_issues],
        )
        .map_err(|e| Error::cache("prune issues", e))?;
    // The files of their diffs went with them; their text goes too
    // (NEX-107): blobs live only while a stored diff names them.
    tx.execute(
        "DELETE FROM blobs WHERE oid NOT IN
           (SELECT blob_oid FROM pr_diff_files WHERE blob_oid IS NOT NULL)",
        [],
    )
    .map_err(|e| Error::cache("prune blobs", e))?;
    // A commit's files live while a stored commit list of its repo names
    // the commit (NEX-33): a PR that went, or a force push, frees them.
    let commit_files = tx
        .execute(
            "DELETE FROM commit_file_lists WHERE NOT EXISTS (
               SELECT 1 FROM pr_commit_list_commits c
               JOIN pull_requests p ON p.pk = c.pr_pk
               WHERE c.oid = commit_file_lists.oid
                 AND p.repo_db_id = commit_file_lists.repo_db_id)",
            [],
        )
        .map_err(|e| Error::cache("prune commit files", e))?;
    // `:xray path` (NEX-234): a repo's facts (with its CODEOWNERS text)
    // stay as long as a PR does; merged PRs as far back as a window may
    // reach, also for a repo whose PR's base drift was read (NEX-387). Each deleted row counts, so the WAL is emptied after.
    let merged_cutoff = now_ms - crate::xray::path::MAX_SINCE_MS;
    let mut path_rows = 0;
    for (sql, cut) in [
        ("DELETE FROM path_facts WHERE fetched_at_ms < ?1", cutoff),
        (
            "DELETE FROM merged_windows WHERE to_ms < ?1
               OR repo_db_id NOT IN (SELECT repo_db_id FROM path_facts
                                     UNION SELECT p.repo_db_id FROM pr_base_drift d
                                     JOIN pull_requests p ON p.pk = d.pr_pk)",
            merged_cutoff,
        ),
        (
            "UPDATE merged_windows SET from_ms = ?1 WHERE from_ms < ?1",
            merged_cutoff,
        ),
        (
            "DELETE FROM merged_prs WHERE merged_at_ms < ?1
               OR repo_db_id NOT IN (SELECT repo_db_id FROM merged_windows)",
            merged_cutoff,
        ),
    ] {
        path_rows += tx
            .execute(sql, [cut])
            .map_err(|e| Error::cache("prune merged PRs", e))?;
    }
    // The review wait (#891): PRs merged over 30 days ago go, and a
    // window moves up with them; a read that ended before goes whole.
    let wait_cutoff = now_ms - crate::review_wait::WINDOW_DAYS * 86_400_000;
    for sql in [
        "DELETE FROM review_wait_reads WHERE read_ms < ?1",
        "DELETE FROM review_wait_prs WHERE merged_at_ms < ?1",
        // A not whole read's window from an older read.
        "UPDATE review_wait_reads SET from_ms = NULL, to_ms = NULL WHERE to_ms < ?1",
        "UPDATE review_wait_reads SET from_ms = ?1 WHERE from_ms < ?1",
    ] {
        path_rows += tx
            .execute(sql, [wait_cutoff])
            .map_err(|e| Error::cache("prune review waits", e))?;
    }
    // Before the repos: one stays while it has an event.
    let events = prune_events(tx, now_ms)?;
    tx.execute(
        "DELETE FROM repos WHERE repo_db_id NOT IN (SELECT repo_db_id FROM pull_requests)
           AND repo_db_id NOT IN (SELECT repo_db_id FROM events)
           AND repo_db_id NOT IN (SELECT repo_db_id FROM world)
           AND repo_db_id NOT IN (SELECT repo_db_id FROM path_facts)
           AND repo_db_id NOT IN (SELECT repo_db_id FROM issues)
           -- NEX-440: the census's PRs go with their repo (a cascade).
           AND repo_db_id NOT IN (SELECT repo_db_id FROM census_prs)
           AND repo_db_id NOT IN (SELECT repo_db_id FROM triage_repos WHERE fetched_at_ms >= ?1)",
        [cutoff],
    )
    .map_err(|e| Error::cache("prune repos", e))?;
    if deleted > 0 {
        // Both manual and daily pruning must remove old FTS segments.
        // `secure_delete` then zeroes the freed pages (NEX-83, NEX-32).
        // About 1 s at 10,000 PRs, at most once a day in the session.
        rewrite_indexes(tx, super::schema::SEARCH_INDEXES)?;
    } else if events > 0 {
        rewrite_indexes(tx, &["landed_fts", "landed_trigram"])?;
    }
    Ok((deleted, commit_files + path_rows + events))
}

/// A landed PR's closing links as `landed_pr_closes.issues_json` stores
/// them (#613): `[["owner/name", number], ...]`.
pub(super) fn closes_json(issues: &[(String, u64)]) -> String {
    serde_json::to_string(issues).expect("strings and integers serialize")
}

pub(super) fn labels_json(labels: &[Label]) -> String {
    serde_json::Value::Array(
        labels
            .iter()
            .map(|l| serde_json::json!({ "name": l.name, "color": l.color }))
            .collect(),
    )
    .to_string()
}

/// SQLite integers are signed. Host IDs above `i64::MAX` are rejected loudly
/// instead of wrapping into a wrong key.
pub(super) fn to_i64(value: u64, what: &str) -> Result<i64> {
    i64::try_from(value)
        .map_err(|_| Error::Internal(format!("{what} {value} is too large to store")))
}

/// Where a runs list starts after this read (`*_kept_ms`, #663). A read is whole from
/// now back to its own start. One that holds a run of the stored list is one
/// list with it, so the stored start holds: between the two no run is
/// removed. But not below a run that had not ended: no read brings it
/// again, so how it ended is not known. A read that holds none leaves a gap:
/// the list starts at its own start. Run it before the runs are stored.
fn list_start(
    tx: &Connection,
    repo: i64,
    event: &str,
    l: &crate::landed::RepoLanded,
) -> Result<Option<i64>> {
    let read = if event == "push" { &l.push } else { &l.queue };
    let Some(own) = read.as_ref().and_then(|r| r.since_ms) else {
        return Ok(None);
    };
    let ids: Vec<u64> = (l.runs.iter())
        .filter(|r| r.event == event)
        .map(|r| r.run_id)
        .collect();
    let ids = serde_json::to_string(&ids).expect("numbers serialize");
    let stored: Option<(i64, Option<i64>)> = tx
        .query_row(
            "SELECT s.since, (SELECT max(u.created_at_ms) FROM workflow_runs u
                              WHERE u.repo_db_id = ?1 AND u.event = ?2
                                AND u.status <> 'completed' AND u.created_at_ms < ?4)
             FROM (SELECT CASE ?2 WHEN 'push' THEN coalesce(push_kept_ms, push_since_ms)
                                  ELSE coalesce(queue_kept_ms, queue_since_ms) END AS since
                   FROM landed_sync WHERE repo_db_id = ?1) s
             WHERE s.since IS NOT NULL
               AND EXISTS (SELECT 1 FROM json_each(?3) j
                             JOIN workflow_runs w ON w.run_id = j.value
                           WHERE w.repo_db_id = ?1 AND w.event = ?2
                             AND w.created_at_ms >= s.since)",
            params![repo, event, ids, own],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| Error::cache("compare the runs lists", e))?;
    Ok(Some(match stored {
        Some((since, unended)) => own.min(unended.map_or(since, |u| u.max(since))),
        None => own,
    }))
}

/// Store one repo's landed sync in one transaction (NEX-50): the mapped
/// events, the landed commits, the runs, and where the runs lists stand.
/// Runs older than the reach go. Returns the commit, size and run rows
/// written.
pub(super) fn record_landed(
    conn: &mut Connection,
    l: &crate::landed::RepoLanded,
    part: crate::landed::Part,
    started_ms: i64,
    now_ms: i64,
) -> Result<usize> {
    use crate::landed::PrLink;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let repo = to_i64(l.repo_db_id, "repo ID")?;
    let (last_success, last_attempt): (Option<i64>, Option<i64>) = tx
        .query_row(
            "SELECT last_success_ms, last_attempt_ms FROM landed_sync WHERE repo_db_id = ?1",
            [repo],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read landed sync", e))?
        .unwrap_or_default();
    if last_success.is_some_and(|last| clock_stepped(started_ms, last)) {
        tracing::warn!("the clock stepped back: this landed sync counts as the newest");
    }
    // Older than the stored success (`older`; another process's manual
    // sync may finish first): nothing of it is stored (NEX-277). Its ETags,
    // chain and frontier go on from a state that is no longer there, and
    // the newer sync leaves the events it did not map for the next one.
    if last_success.is_some_and(|last| older(started_ms, last)) {
        tracing::debug!(repo, "a landed sync older than the stored one: not stored");
        return Ok(0);
    }
    // Older than the last attempt only: newer data, but that error stays.
    let newest_attempt = last_attempt.is_none_or(|last| !older(started_ms, last));
    let push_old = old_copy(&tx, repo, "push", l)?;
    let queue_old = old_copy(&tx, repo, "merge_group", l)?;
    let old = push_old || queue_old;
    // Before the runs are stored: what the last read held.
    let push_kept = list_start(&tx, repo, "push", l)?;
    let queue_kept = list_start(&tx, repo, "merge_group", l)?;
    if old {
        tracing::warn!(
            repo = l.repo_db_id,
            push = push_old,
            merge_group = queue_old,
            "a runs list answered an old copy: kept the stored runs"
        );
    }
    let mut added = 0;
    // Rule 119: the landings below name these events.
    insert_events(&tx, l.repo_db_id, &l.missed.events, started_ms)?;
    for oid in &l.missed.asked {
        tx.prepare_cached(
            "UPDATE main_chain SET missed_asked_ms = ?3 WHERE repo_db_id = ?1 AND oid = ?2",
        )
        .and_then(|mut s| s.execute(params![repo, oid, started_ms]))
        .map_err(|e| Error::cache("store the merges asked for", e))?;
    }
    // The last mapping number given out (NEX-380): it only grows, also
    // when landed commits are deleted.
    let mut mapped: i64 = tx
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'landed_seq'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("read the landed sequence", e))?;
    {
        // A commit mapped again keeps its number (NEX-380): `mapped_seq`
        // is not in the update, so the row answers its old one.
        let mut commit = tx
            .prepare_cached(
                "INSERT INTO landed_commits (repo_db_id, oid, event_key, position, headline,
                   author_login, pr_state, pr_number, reverts_known, reverts_oid, pr_title,
                   pr_author, pr_author_kind, mapped_seq, pr_person_reviewed,
                   pr_author_association)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?15, ?9, ?10, ?11, ?12, ?13, ?14, ?16)
                 ON CONFLICT (repo_db_id, oid) DO UPDATE SET
                   event_key = excluded.event_key, position = excluded.position,
                   headline = excluded.headline, author_login = excluded.author_login,
                   pr_state = excluded.pr_state, pr_number = excluded.pr_number,
                   reverts_known = excluded.reverts_known, reverts_oid = excluded.reverts_oid,
                   pr_title = excluded.pr_title, pr_author = excluded.pr_author,
                   pr_author_kind = excluded.pr_author_kind,
                   pr_person_reviewed = excluded.pr_person_reviewed,
                   pr_author_association = excluded.pr_author_association,
                   -- A size read stays with its PR.
                   pr_size_at_ms = CASE WHEN excluded.pr_number IS landed_commits.pr_number
                                   THEN landed_commits.pr_size_at_ms END,
                   pr_additions = CASE WHEN excluded.pr_number IS landed_commits.pr_number
                                  THEN landed_commits.pr_additions END,
                   pr_deletions = CASE WHEN excluded.pr_number IS landed_commits.pr_number
                                  THEN landed_commits.pr_deletions END,
                   pr_changed_files = CASE WHEN excluded.pr_number IS landed_commits.pr_number
                                      THEN landed_commits.pr_changed_files END
                 RETURNING mapped_seq",
            )
            .map_err(|e| Error::cache("prepare landed commits", e))?;
        // The commits of a squash of several reverts (#831, rule 97): the
        // read replaces what the row held.
        let mut clear_targets = tx
            .prepare_cached("DELETE FROM landed_revert_targets WHERE repo_db_id = ?1 AND oid = ?2")
            .map_err(|e| Error::cache("prepare landed revert targets", e))?;
        let mut target = tx
            .prepare_cached(
                "INSERT INTO landed_revert_targets (repo_db_id, oid, target_oid)
                 VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
            )
            .map_err(|e| Error::cache("prepare landed revert targets", e))?;
        for c in &l.commits {
            let (state, number) = match c.pr {
                PrLink::Pr(n) => ("pr", Some(to_i64(n, "PR number")?)),
                PrLink::None => ("none", None),
                PrLink::Unknown => ("unknown", None),
            };
            // Facts go only with a PR (the schema refuses others).
            let facts = c.pr_facts.as_ref().filter(|_| number.is_some());
            let seq: i64 = commit
                .query_row(
                    params![
                        repo,
                        c.oid,
                        c.event_key,
                        i64::from(c.position),
                        c.headline,
                        c.author_login,
                        state,
                        number,
                        c.reverts.oid(),
                        facts.map(|f| f.title.as_str()),
                        facts.and_then(|f| f.author_login.as_deref()),
                        facts.and_then(|f| kind_param(f.author_login.as_deref(), f.author_kind)),
                        mapped + 1,
                        facts.and_then(|f| f.person_reviewed),
                        // #726: a revert the message names but gic cannot
                        // read stays not known (rule 23).
                        c.reverts.is_known(),
                        facts.and_then(|f| f.author_association.as_deref())
                    ],
                    |r| r.get(0),
                )
                .map_err(|e| Error::cache(format!("store landed commit {}", c.oid), e))?;
            clear_targets
                .execute(params![repo, c.oid])
                .map_err(|e| Error::cache(format!("clear what {} reverts", c.oid), e))?;
            for t in c.reverts.several() {
                target
                    .execute(params![repo, c.oid, t])
                    .map_err(|e| Error::cache(format!("store what {} reverts", c.oid), e))?;
            }
            if seq == mapped + 1 {
                mapped = seq;
            }
            added += 1;
        }
        // Rule 121: a PR found since. A link another sync stored stays.
        let mut link = tx
            .prepare_cached(
                "UPDATE landed_commits SET pr_state = ?3, pr_number = ?4, pr_title = ?5,
                   pr_author = ?6, pr_author_kind = ?7, pr_person_reviewed = ?8,
                   pr_author_association = ?9
                 WHERE repo_db_id = ?1 AND oid = ?2 AND pr_state = 'unknown'",
            )
            .map_err(|e| Error::cache("prepare the PRs of landings", e))?;
        for c in &l.links {
            let (state, number) = match c.link {
                PrLink::Pr(n) => ("pr", Some(to_i64(n, "PR number")?)),
                PrLink::None => ("none", None),
                PrLink::Unknown => continue,
            };
            let facts = c.facts.as_ref().filter(|_| number.is_some());
            added += link
                .execute(params![
                    repo,
                    c.oid,
                    state,
                    number,
                    facts.map(|f| f.title.as_str()),
                    facts.and_then(|f| f.author_login.as_deref()),
                    facts.and_then(|f| kind_param(f.author_login.as_deref(), f.author_kind)),
                    facts.and_then(|f| f.person_reviewed),
                    facts.and_then(|f| f.author_association.as_deref())
                ])
                .map_err(|e| Error::cache(format!("store the PR of {}", c.oid), e))?;
        }
        tx.execute(
            "UPDATE meta SET value = CAST(?1 AS TEXT) WHERE key = 'landed_seq'",
            [mapped],
        )
        .map_err(|e| Error::cache("store the landed sequence", e))?;
        // Each merged PR's size, on every commit of the PR.
        let mut size = tx
            .prepare_cached(
                "UPDATE landed_commits SET pr_size_at_ms = ?3, pr_additions = ?4,
                   pr_deletions = ?5, pr_changed_files = ?6
                 WHERE repo_db_id = ?1 AND pr_number = ?2
                   AND (?4 IS NOT NULL OR pr_additions IS NULL)",
            )
            .map_err(|e| Error::cache("prepare landed PR sizes", e))?;
        // The tie goes only with the PR's title (a schema check).
        let mut tie = tx
            .prepare_cached(
                "UPDATE landed_commits SET pr_author_association = ?3
                 WHERE repo_db_id = ?1 AND pr_number = ?2
                   AND pr_title IS NOT NULL AND pr_author_association IS NULL",
            )
            .map_err(|e| Error::cache("prepare landed PR ties", e))?;
        for s in &l.sizes {
            if let Some(a) = &s.author_association {
                added += tie
                    .execute(params![repo, to_i64(s.number, "PR number")?, a])
                    .map_err(|e| Error::cache(format!("store the tie of PR {}", s.number), e))?;
            }
            let n = |v: u64, what: &str| to_i64(v, what);
            // A size stored counts as written: the feeds read again at once
            // (founder report 2026-11-06). A read without counts shows nothing new.
            let stored = size
                .execute(params![
                    repo,
                    to_i64(s.number, "PR number")?,
                    started_ms,
                    s.size.map(|s| n(s.additions, "additions")).transpose()?,
                    s.size.map(|s| n(s.deletions, "deletions")).transpose()?,
                    s.size
                        .map(|s| n(s.changed_files, "changed files"))
                        .transpose()?,
                ])
                .map_err(|e| Error::cache(format!("store the size of PR {}", s.number), e))?;
            if s.size.is_some() {
                added += stored;
            }
        }
        // #613: the issues each merged PR closes, for the PR's update the
        // read saw, and the PRs with no links to read. A read that started
        // before the stored one changes nothing, unless the stored one is
        // from after a backward clock step. A row stored ends the PR's
        // strikes. Only a changed answer counts as written: the same
        // answer again must not repaint the feeds (review of #430).
        let mut stored_closes = tx
            .prepare_cached(
                "SELECT kind, updated_ms, more, issues_json FROM landed_pr_closes
                 WHERE repo_db_id = ?1 AND pr_number = ?2",
            )
            .map_err(|e| Error::cache("prepare landed PR closing links", e))?;
        let mut closes = tx
            .prepare_cached(
                "INSERT INTO landed_pr_closes
                   (repo_db_id, pr_number, kind, updated_ms, read_ms, more, issues_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (repo_db_id, pr_number) DO UPDATE SET
                   kind = excluded.kind, updated_ms = excluded.updated_ms,
                   read_ms = excluded.read_ms, more = excluded.more,
                   issues_json = excluded.issues_json
                 WHERE landed_pr_closes.read_ms <= excluded.read_ms
                    OR landed_pr_closes.read_ms > excluded.read_ms + ?8",
            )
            .map_err(|e| Error::cache("prepare landed PR closing links", e))?;
        let mut cleared = tx
            .prepare_cached(
                "DELETE FROM landed_pr_closes_failed WHERE repo_db_id = ?1 AND pr_number = ?2",
            )
            .map_err(|e| Error::cache("prepare landed PR closing links", e))?;
        let rows = l
            .closes
            .reads
            .iter()
            .map(|c| {
                (
                    c.number,
                    "read",
                    Some(c.updated_ms),
                    c.more,
                    closes_json(&c.issues),
                )
            })
            .chain(l.closes.unreadable.iter().map(|(n, at)| {
                let kind = if at.is_some() { "not_merged" } else { "gone" };
                (*n, kind, *at, false, "[]".to_owned())
            }));
        for (n, kind, updated_ms, more, issues) in rows {
            let number = to_i64(n, "PR number")?;
            type Stored = (String, Option<i64>, bool, String);
            let before: Option<Stored> = stored_closes
                .query_row(params![repo, number], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .optional()
                .map_err(|e| Error::cache(format!("read the closing links of PR {number}"), e))?;
            let wrote = closes
                .execute(params![
                    repo,
                    number,
                    kind,
                    updated_ms,
                    started_ms,
                    more,
                    issues,
                    CLOCK_STEP_MS
                ])
                .map_err(|e| Error::cache(format!("store the closing links of PR {number}"), e))?;
            if wrote > 0 {
                cleared
                    .execute(params![repo, number])
                    .map_err(|e| Error::cache(format!("clear the strikes of PR {number}"), e))?;
                if before != Some((kind.to_owned(), updated_ms, more, issues)) {
                    added += 1;
                }
            }
        }
        // A strike for each PR whose read failed for a reason the same
        // query meets again (`events::FAILED_AGAIN`). It shows nothing new.
        let mut strike = tx
            .prepare_cached(
                "INSERT INTO landed_pr_closes_failed (repo_db_id, pr_number, failures, failed_at_ms)
                 VALUES (?1, ?2, 1, ?3)
                 ON CONFLICT (repo_db_id, pr_number) DO UPDATE SET
                   failures = landed_pr_closes_failed.failures + 1,
                   failed_at_ms = excluded.failed_at_ms",
            )
            .map_err(|e| Error::cache("prepare landed PR closing-link strikes", e))?;
        for n in &l.closes.failed {
            strike
                .execute(params![repo, to_i64(*n, "PR number")?, started_ms])
                .map_err(|e| Error::cache(format!("store a strike for PR {n}"), e))?;
        }
        let mut event = tx
            .prepare_cached(
                "INSERT INTO landed_events (event_key, state) VALUES (?1, ?2)
                 ON CONFLICT (event_key) DO UPDATE SET state = excluded.state",
            )
            .map_err(|e| Error::cache("prepare landed events", e))?;
        for (key, state) in &l.events {
            event
                .execute(params![key, state.as_str()])
                .map_err(|e| Error::cache(format!("store landed event {key}"), e))?;
        }
        // Rule 119: the host's own event came late and took the landings.
        if !l.commits.is_empty() {
            tx.execute(
                "DELETE FROM events WHERE repo_db_id = ?1 AND event_key LIKE 'activity:merge-%'
                   AND NOT EXISTS (SELECT 1 FROM landed_commits c
                                   WHERE c.event_key = events.event_key)",
                [repo],
            )
            .map_err(|e| Error::cache("remove events the host sent late", e))?;
        }
        // A run's state never goes back (NEX-152): GitHub's runs list
        // can answer from an old copy. An older attempt is old news, and
        // an ended attempt ends only once; a re-run counts up the attempt.
        // A re-run of an attempt stored as failed keeps that attempt: the
        // evidence for "passed on retry" (NEX-162).
        // NEX-440: attempt 1's start, end and conclusion as gic first saw
        // them; a re-run never replaces them. They come only from a read
        // of attempt 1 that the host named (`attempt_given`: a host that
        // gives no attempt stores 1, and its times can be attempt 3's),
        // and the upsert takes no attempt below the stored one: a run
        // first seen at attempt 2 never has them.
        let mut run = tx
            .prepare_cached(
                "INSERT INTO workflow_runs (run_id, repo_db_id, workflow_id, name, event, head_sha,
                   status, conclusion, attempt, created_at_ms, fetched_at_ms, started_at_ms,
                   updated_at_ms, first_started_ms, first_ended_ms, first_conclusion)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?13, ?14,
                   CASE WHEN ?9 = 1 AND ?15 THEN ?13 END,
                   CASE WHEN ?9 = 1 AND ?15 AND ?7 = 'completed' AND ?8 IS NOT NULL THEN ?14 END,
                   CASE WHEN ?9 = 1 AND ?15 AND ?7 = 'completed' AND ?14 IS NOT NULL THEN ?8 END)
                 ON CONFLICT (run_id) DO UPDATE SET
                   status = excluded.status, conclusion = excluded.conclusion,
                   attempt = excluded.attempt, name = excluded.name,
                   fetched_at_ms = excluded.fetched_at_ms,
                   started_at_ms = excluded.started_at_ms,
                   updated_at_ms = excluded.updated_at_ms,
                   first_started_ms = coalesce(workflow_runs.first_started_ms,
                                               excluded.first_started_ms),
                   first_ended_ms = coalesce(workflow_runs.first_ended_ms,
                                             excluded.first_ended_ms),
                   first_conclusion = coalesce(workflow_runs.first_conclusion,
                                               excluded.first_conclusion),
                   failed_attempt = CASE
                     WHEN excluded.attempt > workflow_runs.attempt
                          AND workflow_runs.status = 'completed'
                          AND workflow_runs.conclusion IN ('failure', 'timed_out', 'startup_failure')
                     THEN workflow_runs.attempt
                     ELSE workflow_runs.failed_attempt END,
                   -- NEX-335: gic saw how the attempt just before this
                   -- one ended, so it need not read it. Not after a skip:
                   -- the attempt between is not known.
                   earlier_read = CASE
                     WHEN excluded.attempt = workflow_runs.attempt + 1
                          AND workflow_runs.status = 'completed'
                     THEN excluded.attempt
                     ELSE workflow_runs.earlier_read END,
                   -- A job count holds for its attempt only.
                   jobs = CASE WHEN excluded.attempt > workflow_runs.attempt THEN NULL
                               ELSE workflow_runs.jobs END,
                   -- Failed jobs too (NEX-304).
                   failed_jobs = CASE WHEN excluded.attempt > workflow_runs.attempt THEN NULL
                                      ELSE workflow_runs.failed_jobs END
                 WHERE (excluded.fetched_at_ms >= workflow_runs.fetched_at_ms
                        OR workflow_runs.fetched_at_ms > excluded.fetched_at_ms + ?12)
                   AND (excluded.attempt > workflow_runs.attempt
                        OR (excluded.attempt = workflow_runs.attempt
                            AND (workflow_runs.status <> 'completed'
                                 OR (excluded.status = 'completed'
                                     AND excluded.conclusion IS workflow_runs.conclusion))))
                   -- Only a change counts as written (NEX-222): an unchanged
                   -- run woke the feeds and made `landed=` count every run
                   -- read again. A time from before a clock step is fixed.
                   AND (excluded.status IS NOT workflow_runs.status
                        OR excluded.conclusion IS NOT workflow_runs.conclusion
                        OR excluded.attempt IS NOT workflow_runs.attempt
                        OR excluded.name IS NOT workflow_runs.name
                        OR excluded.started_at_ms IS NOT workflow_runs.started_at_ms
                        OR excluded.updated_at_ms IS NOT workflow_runs.updated_at_ms
                        OR workflow_runs.fetched_at_ms > excluded.fetched_at_ms + ?12)",
            )
            .map_err(|e| Error::cache("prepare runs", e))?;
        for r in &l.runs {
            if (r.event == "push" && push_old) || (r.event == "merge_group" && queue_old) {
                continue;
            }
            added += run
                .execute(params![
                    to_i64(r.run_id, "run ID")?,
                    repo,
                    to_i64(r.workflow_id, "workflow ID")?,
                    r.name,
                    r.event,
                    r.head_sha,
                    r.status,
                    r.conclusion,
                    i64::from(r.attempt),
                    r.created_at_ms,
                    started_ms,
                    CLOCK_STEP_MS,
                    r.started_at_ms,
                    r.updated_at_ms,
                    r.attempt_given
                ])
                .map_err(|e| Error::cache(format!("store run {}", r.run_id), e))?;
        }
        // NEX-335: an earlier attempt read, and a job count, hold only
        // while the run is still at the attempt they were read for.
        let mut earlier = tx
            .prepare_cached(
                "UPDATE workflow_runs SET earlier_read = ?3,
                   failed_attempt = CASE WHEN ?4 THEN ?3 - 1 ELSE failed_attempt END
                 WHERE run_id = ?1 AND repo_db_id = ?2 AND attempt = ?3
                   AND earlier_read IS NOT ?3",
            )
            .map_err(|e| Error::cache("prepare earlier attempts", e))?;
        for a in &l.run_facts.earlier {
            added += earlier
                .execute(params![
                    to_i64(a.run_id, "run ID")?,
                    repo,
                    i64::from(a.attempt),
                    a.failed
                ])
                .map_err(|e| {
                    Error::cache(format!("store the earlier attempt of run {}", a.run_id), e)
                })?;
        }
        let mut jobs = tx
            .prepare_cached(
                "UPDATE workflow_runs SET jobs = ?4
                 WHERE run_id = ?1 AND repo_db_id = ?2 AND attempt = ?3 AND jobs IS NOT ?4",
            )
            .map_err(|e| Error::cache("prepare job counts", e))?;
        // A deleted run (#1018): no row shows anything new.
        let mut gone = tx
            .prepare_cached(
                "UPDATE workflow_runs SET jobs_gone_attempt = ?3
                 WHERE run_id = ?1 AND repo_db_id = ?2 AND attempt = ?3",
            )
            .map_err(|e| Error::cache("prepare deleted runs", e))?;
        for j in &l.run_facts.jobs_gone {
            gone.execute(params![to_i64(j.0, "run ID")?, repo, i64::from(j.1)])
                .map_err(|e| Error::cache(format!("store the deleted run {}", j.0), e))?;
        }
        for j in &l.run_facts.jobs {
            added += jobs
                .execute(params![
                    to_i64(j.run_id, "run ID")?,
                    repo,
                    i64::from(j.attempt),
                    to_i64(j.jobs, "job count")?
                ])
                .map_err(|e| Error::cache(format!("store the jobs of run {}", j.run_id), e))?;
        }
        // NEX-333: GitHub's rollup of each landed commit read. Failed
        // checks hold only for the read they came with (review of #497):
        // a check can fail later under the same state. So a failing
        // rollup read without its checks (`?5`) changes nothing while the
        // row names a check that failed (#987): state, names and read
        // time stay together, as of the older read, and the rollup stays
        // due. Dropping the names made a red landing "not known". A list
        // of cancelled checks alone goes: it says "no failure", and the
        // check that failed since may be the one not read.
        // The same for a counted failure (rule 120) when this sync has no
        // new count (`?6`).
        // A first read, or a new state, changes what a row shows.
        let mut state = tx
            .prepare_cached(&format!(
                "UPDATE landed_commits SET rollup_read_ms = ?3, rollup_state = ?4,
                   rollup_failed = NULL, rollup_failed_push = NULL, rollup_passed = NULL,
                   rollup_counted = NULL, rollup_missing_ms = NULL
                 WHERE repo_db_id = ?1 AND oid = ?2
                   AND (rollup_read_ms IS NULL OR rollup_state IS NOT ?4)
                   AND NOT (?5 AND {NAMES_A_FAILURE})
                   AND NOT (?6 AND rollup_counted IS 'failed')"
            ))
            .map_err(|e| Error::cache("prepare rollups", e))?;
        // #905: a rollup read again that still passed keeps its passed
        // checks: no check of it can have failed, and this sync reads no
        // contexts for it. Dropping them made a landing in its first hour
        // (read each sync) "not known" every other sync.
        let mut read_at = tx
            .prepare_cached(&format!(
                "UPDATE landed_commits SET rollup_read_ms = ?3, rollup_failed = NULL,
                   rollup_failed_push = NULL,
                   rollup_passed = CASE WHEN rollup_state = 'SUCCESS' THEN rollup_passed END,
                   rollup_counted = CASE WHEN ?5 THEN rollup_counted END
                 WHERE repo_db_id = ?1 AND oid = ?2
                   AND NOT (?4 AND {NAMES_A_FAILURE})
                   AND NOT (?4 AND NOT ?5 AND rollup_counted IS 'failed')"
            ))
            .map_err(|e| Error::cache("prepare rollups", e))?;
        // NEX-356: GitHub has no such commit. A rollup read before stays;
        // with none, the commit is asked less often. It shows nothing new.
        let mut missing = tx
            .prepare_cached(
                "UPDATE landed_commits SET rollup_missing_ms = ?3
                 WHERE repo_db_id = ?1 AND oid = ?2 AND rollup_read_ms IS NULL",
            )
            .map_err(|e| Error::cache("prepare rollups", e))?;
        let named: std::collections::HashSet<&str> =
            (l.rollups.checks.iter()).map(|c| c.oid.as_str()).collect();
        let counted: std::collections::HashSet<&str> =
            (l.rollups.counts.iter()).map(|(o, _)| o.as_str()).collect();
        for r in &l.rollups.states {
            if !r.found {
                missing
                    .execute(params![repo, r.oid, started_ms])
                    .map_err(|e| Error::cache("store a missing rollup", e))?;
                continue;
            }
            let unnamed = crate::landed::Rollup::of(true, r.state.as_deref())
                == crate::landed::Rollup::Failure
                && !named.contains(r.oid.as_str());
            let has_count = counted.contains(r.oid.as_str());
            added += state
                .execute(params![
                    repo,
                    r.oid,
                    started_ms,
                    r.state,
                    unnamed,
                    unnamed && !has_count
                ])
                .map_err(|e| Error::cache("store a rollup", e))?;
            read_at
                .execute(params![repo, r.oid, started_ms, unnamed, has_count])
                .map_err(|e| Error::cache("store a rollup", e))?;
        }
        let mut checks = tx
            .prepare_cached(
                "UPDATE landed_commits SET rollup_failed = ?3, rollup_failed_push = ?4,
                   rollup_counted = NULL
                 WHERE repo_db_id = ?1 AND oid = ?2 AND rollup_state IN ('FAILURE', 'ERROR')
                   AND (rollup_failed IS NOT ?3 OR rollup_failed_push IS NOT ?4)",
            )
            .map_err(|e| Error::cache("prepare failed checks", e))?;
        // #905: the checks that passed, read with the same contexts, for
        // any read rollup.
        let mut passed = tx
            .prepare_cached(
                "UPDATE landed_commits SET rollup_passed = ?3
                 WHERE repo_db_id = ?1 AND oid = ?2 AND rollup_read_ms IS NOT NULL
                   AND rollup_passed IS NOT ?3",
            )
            .map_err(|e| Error::cache("prepare passed checks", e))?;
        // Rule 120: what the counts say, where no names are stored.
        let mut count = tx
            .prepare_cached(
                "UPDATE landed_commits SET rollup_counted = ?3
                 WHERE repo_db_id = ?1 AND oid = ?2 AND rollup_state IN ('FAILURE', 'ERROR')
                   AND rollup_failed IS NULL AND rollup_counted IS NOT ?3",
            )
            .map_err(|e| Error::cache("prepare check counts", e))?;
        for (oid, counted) in &l.rollups.counts {
            added += count
                .execute(params![repo, oid, counted.as_str()])
                .map_err(|e| Error::cache("store check counts", e))?;
        }
        for c in &l.rollups.checks {
            let json = |checks: &[crate::landed::RollupCheck]| {
                serde_json::to_string(checks).map_err(|e| Error::Internal(e.to_string()))
            };
            added += checks
                .execute(params![repo, c.oid, json(&c.failed)?, json(&c.push)?])
                .map_err(|e| Error::cache("store failed checks", e))?;
            let list =
                serde_json::to_string(&c.passed).map_err(|e| Error::Internal(e.to_string()))?;
            added += passed
                .execute(params![repo, c.oid, list])
                .map_err(|e| Error::cache("store passed checks", e))?;
        }
    }
    let (push_etag, push_since) = l
        .push
        .as_ref()
        .map_or((None, None), |r| (r.etag.clone(), r.since_ms));
    let (queue_etag, queue_since) = l
        .queue
        .as_ref()
        .map_or((None, None), |r| (r.etag.clone(), r.since_ms));
    // A list answered: with pages, or that it did not change.
    let read = |list: &Option<crate::landed::RunsRead>, answered: bool, old: bool| {
        ((list.is_some() || answered) && !old).then_some(started_ms)
    };
    // #908: the tip time a quiet sync read, and when (the sync's start),
    // cleared by a sync that read the history, kept by one that read
    // neither. A new branch name comes with a read (`coalesce` takes it).
    let (tip_at, tip_kept) = match l.tip {
        crate::landed::TipRead::Keep => (None, true),
        crate::landed::TipRead::Quiet(at) => (Some(at), false),
        crate::landed::TipRead::Clear => (None, false),
    };
    // An old copy is no read: its ETag and reach are not stored, the
    // runs are not complete, and the repo shows as not synced now. The
    // next sync reads the list again with the stored ETag.
    // Landings stored alone are no success (#1009): the repo shows as not
    // synced until its runs and releases are read too.
    tx.execute(
        "INSERT INTO landed_sync (repo_db_id, branch, push_etag, queue_etag, push_since_ms,
           queue_since_ms, last_attempt_ms, last_success_ms, last_error, runs_full_ms,
           push_kept_ms, queue_kept_ms, push_read_ms, queue_read_ms, tip_at_ms, tip_read_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, CASE WHEN ?11 IS NULL AND ?19 THEN ?7 END, ?11,
                 CASE WHEN ?10 THEN ?7 END, ?12, ?13, ?14, ?15, ?17,
                 CASE WHEN ?17 IS NOT NULL THEN ?7 END)
         ON CONFLICT (repo_db_id) DO UPDATE SET
           branch = coalesce(excluded.branch, landed_sync.branch),
           tip_at_ms = CASE WHEN ?18 THEN landed_sync.tip_at_ms ELSE excluded.tip_at_ms END,
           tip_read_ms = CASE WHEN ?18 THEN landed_sync.tip_read_ms ELSE excluded.tip_read_ms END,
           push_etag = CASE WHEN ?8 THEN excluded.push_etag ELSE landed_sync.push_etag END,
           push_since_ms = CASE WHEN ?8 THEN excluded.push_since_ms ELSE landed_sync.push_since_ms END,
           queue_etag = CASE WHEN ?9 THEN excluded.queue_etag ELSE landed_sync.queue_etag END,
           queue_since_ms = CASE WHEN ?9 THEN excluded.queue_since_ms ELSE landed_sync.queue_since_ms END,
           push_kept_ms = CASE WHEN ?8 THEN excluded.push_kept_ms ELSE landed_sync.push_kept_ms END,
           queue_kept_ms = CASE WHEN ?9 THEN excluded.queue_kept_ms ELSE landed_sync.queue_kept_ms END,
           push_read_ms = coalesce(excluded.push_read_ms, landed_sync.push_read_ms),
           queue_read_ms = coalesce(excluded.queue_read_ms, landed_sync.queue_read_ms),
           last_attempt_ms = max(landed_sync.last_attempt_ms, excluded.last_attempt_ms),
           last_success_ms = CASE WHEN ?11 IS NULL AND ?19 THEN excluded.last_success_ms
                                  ELSE landed_sync.last_success_ms END,
           last_error = CASE WHEN ?16 THEN ?11 ELSE landed_sync.last_error END,
           runs_full_ms = CASE WHEN ?10 THEN excluded.last_attempt_ms
                               ELSE landed_sync.runs_full_ms END",
        params![
            repo,
            l.branch,
            push_etag,
            queue_etag,
            push_since,
            queue_since,
            started_ms,
            l.push.is_some() && !push_old,
            l.queue.is_some() && !queue_old,
            l.runs_full && !old,
            old.then_some(OLD_COPY),
            push_kept,
            queue_kept,
            read(&l.push, l.run_facts.push_answered, push_old),
            read(&l.queue, l.run_facts.queue_answered, queue_old),
            newest_attempt,
            tip_at,
            tip_kept,
            part == crate::landed::Part::Whole
        ],
    )
    .map_err(|e| Error::cache("store landed sync", e))?;
    if let Some(c) = &l.chain {
        record_chain(&tx, repo, c)?;
    }
    match &l.releases {
        None => {}
        Some(crate::landed::ReleasesRead::Failed(error)) => {
            tx.execute(
                "UPDATE landed_sync SET tags_attempt_ms = max(coalesce(tags_attempt_ms, ?2), ?2),
                   tags_error = ?3
                 WHERE repo_db_id = ?1",
                params![repo, started_ms, error],
            )
            .map_err(|e| Error::cache("store releases failure", e))?;
        }
        Some(crate::landed::ReleasesRead::Read {
            source,
            tags,
            complete_from_ms,
            only_prereleases,
            bare,
        }) => {
            // The list read replaces the stored one as a whole.
            tx.execute("DELETE FROM release_tags WHERE repo_db_id = ?1", [repo])
                .map_err(|e| Error::cache("remove old releases", e))?;
            let mut insert = tx
                .prepare_cached(
                    "INSERT INTO release_tags (repo_db_id, name, commit_oid, at_ms, prerelease,
                       moving, base_seq, latest, branch_point, line_known)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                )
                .map_err(|e| Error::cache("prepare releases", e))?;
            for t in tags {
                insert
                    .execute(params![
                        repo,
                        t.tag.name,
                        t.tag.commit_oid,
                        t.tag.at_ms,
                        t.tag.prerelease,
                        t.moving,
                        t.base_seq,
                        t.tag.latest,
                        t.branch_point.map(|p| p.commits),
                        t.branch_point.and_then(|p| p.known)
                    ])
                    .map_err(|e| Error::cache("store a release", e))?;
            }
            drop(insert);
            tx.execute(
                "UPDATE landed_sync SET tags_source = ?2, tags_complete_from_ms = ?3,
                   tags_attempt_ms = max(coalesce(tags_attempt_ms, ?4), ?4),
                   tags_success_ms = ?4, tags_error = NULL, tags_only_prereleases = ?5,
                   bare_tag = ?6, bare_tag_oid = ?7, bare_tag_ms = ?8
                 WHERE repo_db_id = ?1",
                params![
                    repo,
                    source.as_str(),
                    complete_from_ms,
                    started_ms,
                    only_prereleases,
                    bare.as_ref().map(|t| &t.name),
                    bare.as_ref().map(|t| &t.commit_oid),
                    bare.as_ref().map(|t| t.at_ms)
                ],
            )
            .map_err(|e| Error::cache("store releases state", e))?;
        }
    }
    if let Some(b) = &l.chain_below {
        record_chain_below(&tx, repo, b)?;
    }
    record_chain_reverts(&tx, repo, &l.reverts)?;
    if let Some(crate::landed::ReleasesRead::Read { .. }) = &l.releases {
        keep_releases(&tx, repo)?;
    }
    match &l.frontier {
        crate::landed::Frontier::Keep => {}
        crate::landed::Frontier::Clear => {
            tx.execute(
                "UPDATE landed_sync SET frontier_oid = NULL WHERE repo_db_id = ?1",
                [repo],
            )
            .map_err(|e| Error::cache("clear the landed frontier", e))?;
        }
        // Only a commit the stored chain holds: without the chain (a
        // failed read of releases) the frontier stays where it was.
        crate::landed::Frontier::Set(oid) => {
            tx.execute(
                "UPDATE landed_sync SET frontier_oid = ?2
                 WHERE repo_db_id = ?1
                   AND EXISTS (SELECT 1 FROM main_chain WHERE repo_db_id = ?1 AND oid = ?2)",
                params![repo, oid],
            )
            .map_err(|e| Error::cache("store the landed frontier", e))?;
        }
    }
    // Chain rows below the oldest commit landed in reach, and below the
    // frontier (NEX-175): no answer needs them any more.
    tx.execute(
        "DELETE FROM main_chain WHERE repo_db_id = ?1 AND seq < (
           SELECT min(seq) FROM (
             SELECT mc.seq FROM main_chain mc
             JOIN landed_commits c ON c.repo_db_id = mc.repo_db_id AND c.oid = mc.oid
             JOIN events e ON e.event_key = c.event_key
             WHERE mc.repo_db_id = ?1 AND e.occurred_at_ms >= ?2
             UNION ALL
             SELECT mc.seq FROM main_chain mc
             JOIN landed_sync s ON s.repo_db_id = mc.repo_db_id AND s.frontier_oid = mc.oid
             WHERE mc.repo_db_id = ?1))",
        params![repo, now_ms - crate::landed::REACH.as_millis() as i64],
    )
    .map_err(|e| Error::cache("remove old chain rows", e))?;
    // Runs of commits past the reach: no view shows them any more. The
    // list completeness moves with them.
    let oldest = now_ms - crate::landed::REACH.as_millis() as i64 - 86_400_000;
    tx.execute(
        "DELETE FROM workflow_runs WHERE repo_db_id = ?1 AND created_at_ms < ?2",
        params![repo, oldest],
    )
    .map_err(|e| Error::cache("remove old runs", e))?;
    tx.execute(
        "UPDATE landed_sync SET push_since_ms = max(push_since_ms, ?2),
           queue_since_ms = max(queue_since_ms, ?2), push_kept_ms = max(push_kept_ms, ?2),
           queue_kept_ms = max(queue_kept_ms, ?2)
         WHERE repo_db_id = ?1",
        params![repo, oldest],
    )
    .map_err(|e| Error::cache("move runs completeness", e))?;
    tx.commit().map_err(|e| Error::cache("commit landed", e))?;
    Ok(added)
}

/// A landing's stored check lists name a check that failed, not only
/// cancelled ones (#987). The push workflows' list counts only beside an
/// empty one: a row with stored runs does not read it (`Checks::of`), and
/// would then say "cancelled" by the other list alone.
const NAMES_A_FAILURE: &str = "(EXISTS (SELECT 1 FROM json_each(rollup_failed) j
             WHERE j.value ->> '$.failed' > 0 AND j.value ->> '$.cancelled' IS NOT NULL)
     OR (json_array_length(rollup_failed) = 0
         AND EXISTS (SELECT 1 FROM json_each(rollup_failed_push) j
                     WHERE j.value ->> '$.failed' > 0)))";

/// Why a landed sync kept its stored runs (NEX-152). No host text.
pub(crate) const OLD_COPY: &str = "GitHub answered an old copy of the Actions runs list; \
                            the stored runs stay until a current answer";

/// GitHub's runs list sometimes answers from a copy days or weeks old
/// (NEX-152). An answer whose newest run is older than the newest stored
/// run it covers is such a copy: a run list only grows at the top. A list
/// not read, or answered 304, is no copy.
fn old_copy(
    tx: &rusqlite::Transaction<'_>,
    repo: i64,
    event: &str,
    l: &crate::landed::RepoLanded,
) -> Result<bool> {
    let read = if event == "push" { &l.push } else { &l.queue };
    let Some(since) = read.as_ref().and_then(|r| r.since_ms) else {
        return Ok(false);
    };
    let newest = l
        .runs
        .iter()
        .filter(|r| r.event == event)
        .map(|r| r.created_at_ms)
        .max();
    let stored: Option<i64> = tx
        .query_row(
            "SELECT max(created_at_ms) FROM workflow_runs
             WHERE repo_db_id = ?1 AND event = ?2 AND created_at_ms >= ?3",
            params![repo, event, since],
            |r| r.get(0),
        )
        .map_err(|e| Error::cache("read the newest stored run", e))?;
    Ok(stored.is_some_and(|s| newest.is_none_or(|n| n < s)))
}

/// Bring the stored first-parent chain up to a read (NEX-65). Tags placed
/// on rows that go lose their place.
fn record_chain(
    tx: &rusqlite::Transaction<'_>,
    repo: i64,
    c: &crate::landed::ChainUpdate,
) -> Result<()> {
    if c.reset {
        tx.execute("DELETE FROM main_chain WHERE repo_db_id = ?1", [repo])
            .map_err(|e| Error::cache("reset the branch chain", e))?;
        tx.execute(
            "UPDATE release_tags SET base_seq = NULL WHERE repo_db_id = ?1",
            [repo],
        )
        .map_err(|e| Error::cache("reset release places", e))?;
    } else if let Some(cut) = c.cut_above {
        tx.execute(
            "DELETE FROM main_chain WHERE repo_db_id = ?1 AND seq > ?2",
            params![repo, cut],
        )
        .map_err(|e| Error::cache("cut the branch chain", e))?;
        tx.execute(
            "UPDATE release_tags SET base_seq = NULL WHERE repo_db_id = ?1 AND base_seq > ?2",
            params![repo, cut],
        )
        .map_err(|e| Error::cache("reset release places", e))?;
    }
    let mut insert = tx
        .prepare_cached("INSERT INTO main_chain (repo_db_id, oid, seq) VALUES (?1, ?2, ?3)")
        .map_err(|e| Error::cache("prepare the branch chain", e))?;
    for (oid, seq) in &c.rows {
        insert
            .execute(params![repo, oid, seq])
            .map_err(|e| Error::cache(format!("store chain commit {oid}"), e))?;
    }
    Ok(())
}

/// Put the chain read below the stored chain under its lowest row
/// (NEX-175), if that row is still the lowest. Numbers stay above 0: when
/// they would not, every row and every placed tag moves up first. Tags
/// placed below the chain may sit on the new rows: they are placed again.
fn record_chain_below(
    tx: &rusqlite::Transaction<'_>,
    repo: i64,
    b: &crate::landed::ChainBelow,
) -> Result<()> {
    let (bottom, low, top): (Option<String>, Option<i64>, Option<i64>) = tx
        .query_row(
            "SELECT (SELECT oid FROM main_chain WHERE repo_db_id = ?1 ORDER BY seq LIMIT 1),
                    min(seq), max(seq)
             FROM main_chain WHERE repo_db_id = ?1",
            [repo],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|e| Error::cache("read the chain's lowest row", e))?;
    let (Some(bottom), Some(mut low), Some(top)) = (bottom, low, top) else {
        return Ok(());
    };
    if bottom != b.bottom {
        return Ok(());
    }
    let n = i64::try_from(b.rows.len()).map_err(|_| Error::Internal("chain too long".into()))?;
    if low - n < 1 {
        // Every new number is above every old one: no two rows meet.
        let shift = top + n;
        tx.execute(
            "UPDATE main_chain SET seq = seq + ?2 WHERE repo_db_id = ?1",
            params![repo, shift],
        )
        .map_err(|e| Error::cache("move the branch chain up", e))?;
        tx.execute(
            "UPDATE release_tags SET base_seq = base_seq + ?2
             WHERE repo_db_id = ?1 AND base_seq > 0",
            params![repo, shift],
        )
        .map_err(|e| Error::cache("move release places up", e))?;
        low += shift;
    }
    let mut insert = tx
        .prepare_cached("INSERT INTO main_chain (repo_db_id, oid, seq) VALUES (?1, ?2, ?3)")
        .map_err(|e| Error::cache("prepare the branch chain", e))?;
    for (i, oid) in (1..).zip(&b.rows) {
        insert
            .execute(params![repo, oid, low - i])
            .map_err(|e| Error::cache(format!("store chain commit {oid}"), e))?;
    }
    tx.execute(
        "UPDATE release_tags SET base_seq = NULL
         WHERE repo_db_id = ?1 AND base_seq = 0",
        [repo],
    )
    .map_err(|e| Error::cache("reset release places below the chain", e))?;
    Ok(())
}

/// Store the commit each chain commit reverts (#662, rule 90): from the
/// messages the sync read, then from stored landings (a chain row can come
/// after its landing, and a landing after its row). A message that names
/// a revert gic cannot read (#726) leaves its row not known, and not
/// asked again: its message does not change. One that names several
/// commits (#831) keeps each in `chain_revert_targets` (rule 97).
fn record_chain_reverts(
    tx: &rusqlite::Transaction<'_>,
    repo: i64,
    reverts: &crate::landed::ChainReverts,
) -> Result<()> {
    let mut set = tx
        .prepare_cached(
            "UPDATE main_chain SET reverts_known = 1, reverts_oid = ?3
             WHERE repo_db_id = ?1 AND oid = ?2 AND reverts_known <> 1",
        )
        .map_err(|e| Error::cache("prepare the chain's reverts", e))?;
    let mut not_known = tx
        .prepare_cached(
            "UPDATE main_chain SET reverts_known = 2
             WHERE repo_db_id = ?1 AND oid = ?2 AND reverts_known = 0",
        )
        .map_err(|e| Error::cache("prepare the chain's unread reverts", e))?;
    if let Some(gone) = &reverts.gone {
        not_known
            .execute(params![repo, gone])
            .map_err(|e| Error::cache("store a chain commit that is gone", e))?;
    }
    // Only under a row this read set: a row read before keeps its list.
    let mut target = tx
        .prepare_cached(
            "INSERT INTO chain_revert_targets (repo_db_id, oid, target_oid)
             VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
        )
        .map_err(|e| Error::cache("prepare the chain's revert targets", e))?;
    for (oid, reverts) in &reverts.read {
        let set = match reverts {
            RevertRead::NotRead => continue,
            RevertRead::NotKnown => not_known.execute(params![repo, oid]),
            r => set.execute(params![repo, oid, r.oid()]),
        }
        .map_err(|e| Error::cache(format!("store what chain commit {oid} reverts"), e))?;
        if set == 1 {
            for t in reverts.several() {
                target.execute(params![repo, oid, t]).map_err(|e| {
                    Error::cache(format!("store what chain commit {oid} reverts"), e)
                })?;
            }
        }
    }
    tx.execute(
        "UPDATE main_chain SET reverts_known = 1, reverts_oid = c.reverts_oid
         FROM landed_commits c
         WHERE main_chain.repo_db_id = ?1 AND main_chain.reverts_known <> 1
           AND c.repo_db_id = main_chain.repo_db_id AND c.oid = main_chain.oid
           AND c.reverts_known = 1",
        [repo],
    )
    .map_err(|e| Error::cache("store the reverts of landed chain commits", e))?;
    // A landing's list goes with it (#831). A chain row read before holds
    // the same list: the same commit's message.
    tx.execute(
        "INSERT INTO chain_revert_targets (repo_db_id, oid, target_oid)
         SELECT t.repo_db_id, t.oid, t.target_oid FROM landed_revert_targets t
         JOIN main_chain m ON m.repo_db_id = t.repo_db_id AND m.oid = t.oid
         WHERE t.repo_db_id = ?1 AND m.reverts_known = 1 AND m.reverts_oid IS NULL
         ON CONFLICT DO NOTHING",
        [repo],
    )
    .map_err(|e| Error::cache("store the revert targets of landed chain commits", e))?;
    // And back: a commit can land before the host says what it reverts.
    tx.execute(
        "UPDATE landed_commits SET reverts_known = 1, reverts_oid = m.reverts_oid
         FROM main_chain m
         WHERE landed_commits.repo_db_id = ?1 AND landed_commits.reverts_known = 0
           AND m.repo_db_id = landed_commits.repo_db_id AND m.oid = landed_commits.oid
           AND m.reverts_known = 1",
        [repo],
    )
    .map_err(|e| Error::cache("store the reverts of landings from the chain", e))?;
    tx.execute(
        "INSERT INTO landed_revert_targets (repo_db_id, oid, target_oid)
         SELECT t.repo_db_id, t.oid, t.target_oid FROM chain_revert_targets t
         JOIN landed_commits c ON c.repo_db_id = t.repo_db_id AND c.oid = t.oid
         WHERE t.repo_db_id = ?1 AND c.reverts_known = 1 AND c.reverts_oid IS NULL
         ON CONFLICT DO NOTHING",
        [repo],
    )
    .map_err(|e| Error::cache("store the revert targets of landings from the chain", e))?;
    Ok(())
}

/// Keep the release of each landed commit that this read of releases
/// places in one, before its chain row goes. A commit whose place
/// is not known keeps the release it had, unless the read says that the
/// release moved or was deleted. A known other answer (not released,
/// reverted before a release) removes it.
fn keep_releases(tx: &rusqlite::Transaction<'_>, repo: i64) -> Result<()> {
    use crate::landed::{Kept, Placement, Release, RevertLink};
    let tags = super::read::release_tags(tx, repo)?;
    let state = super::read::tag_state(tx, repo)?;
    let stable_tags = crate::landed::stable_tags(&tags);
    let all = super::read::all_reverts(tx)?;
    let reverts = all.of(repo);
    let mut stored = super::read::kept_releases(tx, repo)?;
    let on_chain: Vec<(String, i64, i64, i64)> = tx
        .prepare_cached(
            "SELECT c.oid, m.seq, e.occurred_at_ms, e.fetched_at_ms FROM main_chain m
             JOIN landed_commits c ON c.repo_db_id = m.repo_db_id AND c.oid = m.oid
             JOIN events e ON e.event_key = c.event_key
             WHERE m.repo_db_id = ?1",
        )
        .and_then(|mut s| {
            s.query_map([repo], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect()
        })
        .map_err(|e| Error::cache("read the landings to keep a release of", e))?;
    let still = |oid: &str, had: Kept| {
        let kept = had.after_read(&tags, &state)?;
        Some(Kept {
            reverted_by: reverts.kept_link(oid).unwrap_or(kept.reverted_by),
            ..kept
        })
    };
    // Each commit's stored release, and what is to be stored.
    let mut now: Vec<(String, Option<Kept>, Option<Kept>)> = Vec::new();
    for (oid, seq, at, fetched) in on_chain {
        let place = |tags: &[_]| reverts.place(&oid, Some(seq), at, fetched, tags, &state);
        let any = place(&tags);
        let had = stored.remove(&oid);
        let keep = match any.placement() {
            Placement::Release(Release::Tag { .. }) => {
                let stable = stable_tags.as_deref().map(place);
                Kept::of(&any, stable.as_ref(), &tags, &state)
            }
            p if p.unknown().is_some() => had.clone().and_then(|k| still(&oid, k)),
            _ => None,
        };
        now.push((oid, had, keep));
    }
    for (oid, had) in stored {
        let keep = still(&oid, had.clone());
        now.push((oid, Some(had), keep));
    }
    let mut put = tx
        .prepare_cached(
            "INSERT INTO kept_releases (repo_db_id, oid, name, commit_oid, at_ms, prerelease,
               published, stable_name, stable_oid, stable_ms, revert_known, reverted_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT (repo_db_id, oid) DO UPDATE SET
               name = excluded.name, commit_oid = excluded.commit_oid, at_ms = excluded.at_ms,
               prerelease = excluded.prerelease, published = excluded.published,
               stable_name = excluded.stable_name, stable_oid = excluded.stable_oid,
               stable_ms = excluded.stable_ms, revert_known = excluded.revert_known,
               reverted_by = excluded.reverted_by",
        )
        .map_err(|e| Error::cache("prepare a kept release", e))?;
    let mut remove = tx
        .prepare_cached("DELETE FROM kept_releases WHERE repo_db_id = ?1 AND oid = ?2")
        .map_err(|e| Error::cache("prepare a kept release's end", e))?;
    for (oid, had, keep) in now.iter().filter(|(_, had, keep)| had != keep) {
        match keep {
            Some(Kept {
                first,
                stable,
                reverted_by,
            }) => put.execute(params![
                repo,
                oid,
                first.name,
                first.commit_oid,
                first.at_ms,
                first.prerelease,
                first.published,
                stable.as_ref().map(|s| &s.name),
                stable.as_ref().map(|s| &s.commit_oid),
                stable.as_ref().map(|s| s.at_ms),
                *reverted_by != RevertLink::Unknown,
                match reverted_by {
                    RevertLink::Commit { oid, .. } => Some(oid),
                    RevertLink::None | RevertLink::Unknown => None,
                },
            ]),
            None => {
                debug_assert!(had.is_some());
                remove.execute(params![repo, oid])
            }
        }
        .map_err(|e| Error::cache(format!("keep the release of {oid}"), e))?;
    }
    Ok(())
}

/// Store what the events sync read of each push's PR (founder report
/// 2026-11-06), and the pushes whose read failed, in one transaction. A
/// read of an event that is gone meanwhile is dropped. Returns the rows
/// that changed what a feed shows: a read that finds what the last one
/// found changes nothing, and the feeds need not read again (review of
/// #430).
///
/// The first read of a PR on a branch marks the earlier pushes on that
/// branch as due when their read found no PR, or failed: the PR was
/// often opened after them, and it is new evidence (second review of
/// #430): their strikes and holds go. A push in `failed` failed alone
/// and takes a strike towards its backoff. One in `held` failed with
/// others, or was not read: it waits `events::HELD_FOR` from now, apart
/// from its strikes, which it keeps as they are.
pub(super) fn record_push_prs(
    conn: &mut Connection,
    repo_db_id: u64,
    reads: &[crate::events::PushPr],
    failed: &[String],
    held: &[String],
    read_at_ms: i64,
) -> Result<usize> {
    let repo = to_i64(repo_db_id, "repo ID")?;
    let n = |v: u64, what: &str| to_i64(v, what);
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin PR reads", e))?;
    // Before the reads are stored: a PR is new when no read found it yet.
    {
        let mut new_pr = tx
            .prepare_cached(
                "SELECT e.git_ref, e.occurred_at_ms FROM events e
                 WHERE e.event_key = ?1 AND NOT EXISTS (
                   SELECT 1 FROM event_pr_reads r WHERE r.repo_db_id = ?2 AND r.pr_number = ?3)",
            )
            .map_err(|e| Error::cache("prepare new PRs", e))?;
        let mut first = Vec::new();
        for read in reads {
            let Some(pr) = &read.pr else { continue };
            let found = new_pr
                .query_row(
                    params![read.event_key, repo, n(pr.number, "PR number")?],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
                )
                .optional()
                .map_err(|e| Error::cache("read new PRs", e))?;
            first.extend(found);
        }
        const EARLIER: &str = "event_key IN (SELECT event_key FROM events
                                 WHERE repo_db_id = ?1 AND git_ref = ?2
                                   AND occurred_at_ms < ?3 AND occurred_at_ms >= ?4)";
        // A push read before is due again, its strikes and hold gone.
        let mut mark = tx
            .prepare_cached(&format!(
                "UPDATE event_pr_reads
                 SET due = 1, failures = 0, failed_at_ms = NULL, held_until_ms = NULL
                 WHERE repo_db_id = ?1 AND pr_number IS NULL AND read_at_ms IS NOT NULL
                   AND {EARLIER}"
            ))
            .map_err(|e| Error::cache("prepare due PR reads", e))?;
        // A push whose only reads failed is read as a new one.
        let mut revive = tx
            .prepare_cached(&format!(
                "DELETE FROM event_pr_reads
                 WHERE repo_db_id = ?1 AND read_at_ms IS NULL AND {EARLIER}"
            ))
            .map_err(|e| Error::cache("prepare failed PR reads due", e))?;
        let window = read_at_ms - crate::events::HISTORY.as_millis() as i64;
        for (git_ref, at) in first {
            mark.execute(params![repo, git_ref, at, window])
                .map_err(|e| Error::cache("mark PR reads due", e))?;
            revive
                .execute(params![repo, git_ref, at, window])
                .map_err(|e| Error::cache("mark failed PR reads due", e))?;
        }
    }
    let mut changed = 0;
    {
        type Shown = (
            Option<i64>,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
        );
        let mut before = tx
            .prepare_cached(
                "SELECT pr_number, head_oid, additions, deletions, changed_files
                 FROM event_pr_reads WHERE event_key = ?1",
            )
            .map_err(|e| Error::cache("prepare PR reads before", e))?;
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO event_pr_reads (event_key, repo_db_id, read_at_ms, pr_number,
                                             head_oid, additions, deletions, changed_files)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8
                 WHERE EXISTS (SELECT 1 FROM events WHERE event_key = ?1)
                 ON CONFLICT (event_key) DO UPDATE SET
                   read_at_ms = excluded.read_at_ms, pr_number = excluded.pr_number,
                   head_oid = excluded.head_oid, additions = excluded.additions,
                   deletions = excluded.deletions, changed_files = excluded.changed_files,
                   due = 0, failures = 0, failed_at_ms = NULL, held_until_ms = NULL",
            )
            .map_err(|e| Error::cache("prepare PR reads", e))?;
        for read in reads {
            let pr = read.pr.as_ref();
            let size = pr.and_then(|p| p.size);
            let shown: Shown = (
                pr.map(|p| n(p.number, "PR number")).transpose()?,
                pr.map(|p| p.head_oid.clone()),
                size.map(|s| n(s.additions, "additions")).transpose()?,
                size.map(|s| n(s.deletions, "deletions")).transpose()?,
                size.map(|s| n(s.changed_files, "changed files"))
                    .transpose()?,
            );
            let was: Shown = before
                .query_row([&read.event_key], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })
                .optional()
                .map_err(|e| Error::cache("read the PR read before", e))?
                .unwrap_or_default();
            let stored = stmt
                .execute(params![
                    read.event_key,
                    repo,
                    read_at_ms,
                    shown.0,
                    shown.1,
                    shown.2,
                    shown.3,
                    shown.4,
                ])
                .map_err(|e| Error::cache(format!("store the PR read of {}", read.event_key), e))?;
            if stored > 0 && shown != was {
                changed += 1;
            }
        }
        let mut fail = tx
            .prepare_cached(
                "INSERT INTO event_pr_reads (event_key, repo_db_id, failures, failed_at_ms)
                 SELECT ?1, ?2, 1, ?3
                 WHERE EXISTS (SELECT 1 FROM events WHERE event_key = ?1)
                 ON CONFLICT (event_key) DO UPDATE SET
                   failures = failures + 1, failed_at_ms = excluded.failed_at_ms, due = 0",
            )
            .map_err(|e| Error::cache("prepare failed PR reads", e))?;
        for key in failed {
            fail.execute(params![key, repo, read_at_ms])
                .map_err(|e| Error::cache(format!("store the failed PR read of {key}"), e))?;
        }
        // A hold neither adds a strike nor restarts a strike's wait. A
        // due mark stays: the push is read once the hold ends.
        let mut hold = tx
            .prepare_cached(
                "INSERT INTO event_pr_reads (event_key, repo_db_id, held_until_ms)
                 SELECT ?1, ?2, ?3
                 WHERE EXISTS (SELECT 1 FROM events WHERE event_key = ?1)
                 ON CONFLICT (event_key) DO UPDATE SET
                   held_until_ms = max(coalesce(held_until_ms, 0), excluded.held_until_ms)",
            )
            .map_err(|e| Error::cache("prepare held PR reads", e))?;
        let until = read_at_ms + crate::events::HELD_FOR.as_millis() as i64;
        for key in held {
            hold.execute(params![key, repo, until])
                .map_err(|e| Error::cache(format!("store the held PR read of {key}"), e))?;
        }
    }
    tx.commit()
        .map_err(|e| Error::cache("commit PR reads", e))?;
    Ok(changed)
}

/// A failed landed sync of one repo; what it stored stays. A failure
/// older than the last success or attempt (`older`) is old news and
/// changes nothing (NEX-277), as in `record_events_failure`.
pub(super) fn record_landed_failure(
    conn: &Connection,
    repo_db_id: u64,
    started_ms: i64,
    error: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO landed_sync (repo_db_id, last_attempt_ms, last_error) VALUES (?1, ?2, ?3)
         ON CONFLICT (repo_db_id) DO UPDATE SET
           last_attempt_ms = max(landed_sync.last_attempt_ms, excluded.last_attempt_ms),
           last_error = excluded.last_error
         WHERE NOT (excluded.last_attempt_ms < coalesce(landed_sync.last_success_ms, 0)
                    AND coalesce(landed_sync.last_success_ms, 0)
                        - excluded.last_attempt_ms <= ?4)
           AND NOT (excluded.last_attempt_ms < landed_sync.last_attempt_ms
                    AND landed_sync.last_attempt_ms - excluded.last_attempt_ms <= ?4)",
        params![
            to_i64(repo_db_id, "repo ID")?,
            started_ms,
            error,
            CLOCK_STEP_MS
        ],
    )
    .map_err(|e| Error::cache("store landed sync failure", e))?;
    Ok(())
}

/// A repo's CI retention as read (NEX-75): the setting, or what a run
/// proves where the token may not read it (rule 118).
pub(super) fn record_retention(
    conn: &mut Connection,
    repo_db_id: u64,
    retention: crate::ci::Retention,
    checked_ms: i64,
) -> Result<()> {
    conn.execute(
        "UPDATE repos SET ci_retention_days = ?2, ci_kept_days = ?3,
                          ci_retention_checked_ms = ?4
         WHERE repo_db_id = ?1",
        params![
            to_i64(repo_db_id, "repo ID")?,
            retention.days,
            retention.at_least,
            checked_ms
        ],
    )
    .map_err(|e| Error::cache("store CI retention", e))?;
    Ok(())
}

/// Store what one `:xray path` read found besides the merged PRs
/// (NEX-234), in one transaction: the repo, the facts and the path's
/// kind. Facts read before the stored ones change only that kind, when
/// they are of the same branch and the kind is newer. A new default
/// branch drops the merged PRs of the old one and their window.
pub(super) fn record_path_facts(
    conn: &mut Connection,
    path: &str,
    f: &crate::xray::path::Facts,
    started_ms: i64,
) -> Result<bool> {
    use crate::xray::path::OwnersFile;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    upsert_repo(&tx, &f.repo, started_ms)?;
    let repo = to_i64(f.repo.db_id, "repo ID")?;
    let (owners, place, text) = match &f.owners {
        OwnersFile::None => ("none", None, None),
        OwnersFile::Text { place, text } => ("text", Some(place.as_str()), Some(text.as_str())),
        OwnersFile::Unreadable { place, why } => (*why, Some(place.as_str()), None),
    };
    let errors = match (&f.owners, &f.owner_errors) {
        (OwnersFile::Text { .. }, Some(lines)) => {
            Some(serde_json::to_string(lines).map_err(|e| Error::Internal(e.to_string()))?)
        }
        _ => None,
    };
    let written = tx
        .execute(
            "INSERT INTO path_facts (repo_db_id, branch, owners, owners_place, owners_text,
               owner_errors, fetched_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (repo_db_id) DO UPDATE SET
               branch = excluded.branch, owners = excluded.owners,
               owners_place = excluded.owners_place, owners_text = excluded.owners_text,
               owner_errors = excluded.owner_errors, fetched_at_ms = excluded.fetched_at_ms
             WHERE excluded.fetched_at_ms >= path_facts.fetched_at_ms
                OR path_facts.fetched_at_ms > excluded.fetched_at_ms + ?8",
            params![
                repo,
                f.branch,
                owners,
                place,
                text,
                errors,
                started_ms,
                CLOCK_STEP_MS
            ],
        )
        .map_err(|e| Error::cache("store path facts", e))?;
    // The kind has its own time: another path's read that started later
    // can end first, and its facts are of the same repo and branch.
    tx.execute(
        "INSERT INTO path_kinds (repo_db_id, path, kind, fetched_at_ms)
         SELECT repo_db_id, ?2, ?3, ?4 FROM path_facts WHERE repo_db_id = ?1 AND branch IS ?5
         ON CONFLICT (repo_db_id, path) DO UPDATE SET
           kind = excluded.kind, fetched_at_ms = excluded.fetched_at_ms
         WHERE excluded.fetched_at_ms >= path_kinds.fetched_at_ms
            OR path_kinds.fetched_at_ms > excluded.fetched_at_ms + ?6",
        params![
            repo,
            path,
            f.kind.as_str(),
            started_ms,
            f.branch,
            CLOCK_STEP_MS
        ],
    )
    .map_err(|e| Error::cache("store a path's kind", e))?;
    if written == 0 {
        tx.commit()
            .map_err(|e| Error::cache("commit a path's kind", e))?;
        return Ok(false);
    }
    for table in ["merged_windows", "merged_prs"] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE repo_db_id = ?1 AND branch IS NOT ?2"),
            params![repo, f.branch],
        )
        .map_err(|e| Error::cache("drop merged PRs of an old branch", e))?;
    }
    tx.commit()
        .map_err(|e| Error::cache("commit path facts", e))?;
    Ok(true)
}

/// Store one slice of merged PRs read whole (NEX-234), in one
/// transaction: each PR with its files and reviews, and the window grows
/// by the slice when they meet. A PR read before its stored row changes
/// nothing. A slice of another branch than the stored facts' is dropped.
pub(super) fn record_merged_slice(
    conn: &mut Connection,
    repo_db_id: u64,
    slice: &crate::xray::path::Slice,
) -> Result<bool> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let repo = to_i64(repo_db_id, "repo ID")?;
    let branch: Option<Option<String>> = tx
        .query_row(
            "SELECT branch FROM path_facts WHERE repo_db_id = ?1",
            [repo],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| Error::cache("read path facts", e))?;
    match branch {
        Some(b) if b.as_deref() != Some(slice.branch.as_str()) => return Ok(false),
        Some(_) => {}
        // No path read yet (base drift, NEX-387): the caller read the
        // default branch from the host. Rows of another branch go.
        None => {
            for table in ["merged_windows", "merged_prs"] {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE repo_db_id = ?1 AND branch <> ?2"),
                    params![repo, slice.branch],
                )
                .map_err(|e| Error::cache("drop merged PRs of another branch", e))?;
            }
        }
    }
    {
        let mut row = tx
            .prepare_cached(
                "INSERT INTO merged_prs (repo_db_id, number, branch, title, author_login,
                   merged_at_ms, merge_oid, listed, total, reviews_json, reviews_total,
                   fetched_at_ms, author_kind)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?14)
                 ON CONFLICT (repo_db_id, number) DO UPDATE SET
                   branch = excluded.branch, title = excluded.title,
                   author_login = excluded.author_login, author_kind = excluded.author_kind,
                   merged_at_ms = excluded.merged_at_ms,
                   merge_oid = excluded.merge_oid, listed = excluded.listed,
                   total = excluded.total, reviews_json = excluded.reviews_json,
                   reviews_total = excluded.reviews_total, fetched_at_ms = excluded.fetched_at_ms
                 WHERE excluded.fetched_at_ms >= merged_prs.fetched_at_ms
                    OR merged_prs.fetched_at_ms > excluded.fetched_at_ms + ?13",
            )
            .map_err(|e| Error::cache("prepare merged PRs", e))?;
        let mut clear = tx
            .prepare_cached("DELETE FROM merged_pr_files WHERE repo_db_id = ?1 AND number = ?2")
            .map_err(|e| Error::cache("prepare merged PR files", e))?;
        let mut file = tx
            .prepare_cached(
                "INSERT OR IGNORE INTO merged_pr_files (repo_db_id, number, path)
                 VALUES (?1, ?2, ?3)",
            )
            .map_err(|e| Error::cache("prepare merged PR files", e))?;
        for pr in &slice.prs {
            let number = to_i64(pr.number, "PR number")?;
            let reviews: Vec<serde_json::Value> = pr
                .reviews
                .iter()
                .map(|r| {
                    serde_json::json!({
                        "login": r.login,
                        "kind": kind_param(r.login.as_deref(), r.kind),
                        "state": r.state,
                        "at_ms": r.at_ms,
                    })
                })
                .collect();
            let reviews = serde_json::Value::Array(reviews).to_string();
            let written = row
                .execute(params![
                    repo,
                    number,
                    slice.branch,
                    pr.title,
                    pr.author.as_deref().filter(|a| !a.is_empty()),
                    pr.merged_at_ms,
                    pr.merge_oid,
                    pr.files.len() as i64,
                    to_i64(pr.files_total, "file count")?,
                    reviews,
                    to_i64(pr.reviews_total, "review count")?,
                    slice.fetched_at_ms,
                    CLOCK_STEP_MS,
                    kind_param(pr.author.as_deref(), pr.author_kind)
                ])
                .map_err(|e| Error::cache(format!("store merged PR {}", pr.number), e))?;
            if written == 0 {
                continue;
            }
            clear
                .execute(params![repo, number])
                .map_err(|e| Error::cache("clear merged PR files", e))?;
            for path in pr.files.iter().filter(|p| !p.is_empty()) {
                file.execute(params![repo, number, path])
                    .map_err(|e| Error::cache("store a merged PR file", e))?;
            }
        }
    }
    // The window grows only by a slice that meets it; else the newer
    // one stays.
    let stored: Option<(i64, i64, i64)> = tx
        .query_row(
            "SELECT from_ms, to_ms, fetched_at_ms FROM merged_windows WHERE repo_db_id = ?1",
            [repo],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| Error::cache("read the merged window", e))?;
    let window = match stored {
        Some((from, to, at)) if slice.from_ms <= to && slice.to_ms >= from => Some((
            from.min(slice.from_ms),
            to.max(slice.to_ms),
            at.max(slice.fetched_at_ms),
        )),
        Some((_, to, _)) if slice.to_ms <= to => None,
        _ => Some((slice.from_ms, slice.to_ms, slice.fetched_at_ms)),
    };
    if let Some((from, to, at)) = window {
        tx.execute(
            "INSERT INTO merged_windows (repo_db_id, branch, from_ms, to_ms, fetched_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (repo_db_id) DO UPDATE SET
               branch = excluded.branch, from_ms = excluded.from_ms, to_ms = excluded.to_ms,
               fetched_at_ms = excluded.fetched_at_ms",
            params![repo, slice.branch, from, to, at],
        )
        .map_err(|e| Error::cache("store the merged window", e))?;
    }
    tx.commit()
        .map_err(|e| Error::cache("commit merged PRs", e))?;
    Ok(true)
}

/// Store a PR's base drift read (NEX-387): the facts replace the stored
/// ones unless those are from a later read (a clock step aside), and a
/// failure stored before this read goes. `false`: the cache holds no
/// such PR, or a later read is stored.
pub(super) fn record_drift(
    conn: &mut Connection,
    id: &PrId,
    f: &crate::drift::Facts,
) -> Result<bool> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let Some(pk) = pr_pk(&tx, id)? else {
        return Ok(false);
    };
    let r = &f.read;
    let written = tx
        .execute(
            "INSERT INTO pr_base_drift (pr_pk, head_oid, base_ref, default_branch, tip_oid,
               tip_at_ms, merge_base_oid, merge_base_at_ms, host_commits, fetched_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT (pr_pk) DO UPDATE SET
               head_oid = excluded.head_oid, base_ref = excluded.base_ref,
               default_branch = excluded.default_branch, tip_oid = excluded.tip_oid,
               tip_at_ms = excluded.tip_at_ms, merge_base_oid = excluded.merge_base_oid,
               merge_base_at_ms = excluded.merge_base_at_ms,
               host_commits = excluded.host_commits, fetched_at_ms = excluded.fetched_at_ms,
               error = CASE WHEN pr_base_drift.error_at_ms <= excluded.fetched_at_ms
                            THEN NULL ELSE pr_base_drift.error END,
               error_head_oid = CASE WHEN pr_base_drift.error_at_ms <= excluded.fetched_at_ms
                                     THEN NULL ELSE pr_base_drift.error_head_oid END,
               error_base_ref = CASE WHEN pr_base_drift.error_at_ms <= excluded.fetched_at_ms
                                     THEN NULL ELSE pr_base_drift.error_base_ref END,
               error_at_ms = CASE WHEN pr_base_drift.error_at_ms <= excluded.fetched_at_ms
                                  THEN NULL ELSE pr_base_drift.error_at_ms END,
               prs_error = CASE WHEN pr_base_drift.prs_error_at_ms <= excluded.fetched_at_ms
                                THEN NULL ELSE pr_base_drift.prs_error END,
               prs_error_at_ms = CASE WHEN pr_base_drift.prs_error_at_ms <= excluded.fetched_at_ms
                                      THEN NULL ELSE pr_base_drift.prs_error_at_ms END
             WHERE pr_base_drift.fetched_at_ms IS NULL
                OR excluded.fetched_at_ms >= pr_base_drift.fetched_at_ms
                OR pr_base_drift.fetched_at_ms > excluded.fetched_at_ms + ?11",
            params![
                pk,
                f.head_oid,
                f.base_ref,
                r.default_branch,
                r.tip_oid,
                r.tip_at_ms,
                r.merge_base_oid,
                r.merge_base_at_ms,
                to_i64(r.host_commits, "commit count")?,
                f.fetched_at_ms,
                CLOCK_STEP_MS
            ],
        )
        .map_err(|e| Error::cache("store base drift", e))?;
    tx.commit()
        .map_err(|e| Error::cache("commit base drift", e))?;
    Ok(written > 0)
}

/// The first release of a merged PR (#42), for its merge commit. An
/// answer that names a release is final: a later one for the same commit
/// does not replace it, nor does one read before the stored one.
pub(super) fn record_first_release(
    conn: &mut Connection,
    id: &PrId,
    merge_oid: &str,
    first: &crate::first_release::FirstRelease,
) -> Result<()> {
    use crate::first_release::Answer;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let Some(pk) = pr_pk(&tx, id)? else {
        return Ok(());
    };
    let (tag, is_pre) = match &first.answer {
        Answer::Released { release, pre } => (Some(release), *pre),
        Answer::NotYet | Answer::NoReleases | Answer::NotKnown => (None, false),
    };
    let pre = first.prerelease.as_ref();
    tx.execute(
        "INSERT INTO pr_first_release (pr_pk, merge_oid, answer, tag, tag_at_ms, tag_is_pre,
                                       pre_tag, pre_at_ms, read_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT (pr_pk) DO UPDATE SET
           merge_oid = excluded.merge_oid, answer = excluded.answer, tag = excluded.tag,
           tag_at_ms = excluded.tag_at_ms, tag_is_pre = excluded.tag_is_pre,
           pre_tag = excluded.pre_tag, pre_at_ms = excluded.pre_at_ms,
           read_at_ms = excluded.read_at_ms
         WHERE pr_first_release.merge_oid <> excluded.merge_oid
            OR (pr_first_release.answer <> 'released'
                AND (excluded.read_at_ms >= pr_first_release.read_at_ms
                     OR pr_first_release.read_at_ms > excluded.read_at_ms + ?10))",
        params![
            pk,
            merge_oid,
            first.answer.as_str(),
            tag.map(|t| &t.name),
            tag.and_then(|t| t.at_ms),
            is_pre,
            pre.map(|t| &t.name),
            pre.and_then(|t| t.at_ms),
            first.read_at_ms,
            CLOCK_STEP_MS
        ],
    )
    .map_err(|e| Error::cache("store a first release", e))?;
    tx.commit()
        .map_err(|e| Error::cache("commit a first release", e))
}

/// A PR's base drift read that failed (NEX-387): `code` is the error's
/// code, for the head and base it asked about (NEX-410). The facts read
/// before stay; an older failure gives way.
pub(super) fn record_drift_failed(
    conn: &mut Connection,
    id: &PrId,
    code: &str,
    at_ms: i64,
    (head, base): (&str, &str),
) -> Result<bool> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let Some(pk) = pr_pk(&tx, id)? else {
        return Ok(false);
    };
    let written = tx
        .execute(
            "INSERT INTO pr_base_drift (pr_pk, error, error_at_ms, error_head_oid, error_base_ref)
             VALUES (?1, ?2, ?3, ?5, ?6)
             ON CONFLICT (pr_pk) DO UPDATE SET
               error = excluded.error, error_at_ms = excluded.error_at_ms,
               error_head_oid = excluded.error_head_oid,
               error_base_ref = excluded.error_base_ref
             WHERE pr_base_drift.error_at_ms IS NULL
                OR excluded.error_at_ms >= pr_base_drift.error_at_ms
                OR pr_base_drift.error_at_ms > excluded.error_at_ms + ?4",
            params![pk, code, at_ms, CLOCK_STEP_MS, head, base],
        )
        .map_err(|e| Error::cache("store a base drift failure", e))?;
    tx.commit()
        .map_err(|e| Error::cache("commit a base drift failure", e))?;
    Ok(written > 0)
}

/// A read of the merged PRs that failed after a good compare (NEX-410):
/// the commit facts stay fresh; only the PRs are partial. Stored only
/// with facts, and an older failure gives way.
pub(super) fn record_drift_prs_failed(
    conn: &mut Connection,
    id: &PrId,
    code: &str,
    at_ms: i64,
) -> Result<bool> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let Some(pk) = pr_pk(&tx, id)? else {
        return Ok(false);
    };
    let written = tx
        .execute(
            "UPDATE pr_base_drift SET prs_error = ?2, prs_error_at_ms = ?3
             WHERE pr_pk = ?1 AND head_oid IS NOT NULL
               AND (prs_error_at_ms IS NULL OR ?3 >= prs_error_at_ms
                    OR prs_error_at_ms > ?3 + ?4)",
            params![pk, code, at_ms, CLOCK_STEP_MS],
        )
        .map_err(|e| Error::cache("store a merged PRs failure", e))?;
    tx.commit()
        .map_err(|e| Error::cache("commit a merged PRs failure", e))?;
    Ok(written > 0)
}

/// One whole read of a repo's merged PRs for the review wait (#891,
/// `review_wait::read`): the newest PRs merged into `branch` from
/// `from_ms` to `to_ms`, every one of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewWaitRead {
    pub branch: String,
    pub from_ms: i64,
    pub to_ms: i64,
    pub prs: Vec<crate::review_wait::MergedPr>,
    pub fetched_at_ms: i64,
}

/// The guard of a review wait read: a read that started before the
/// stored one changes nothing. `step`: the parameter that holds
/// `CLOCK_STEP_MS` (a stored time far ahead is from before a clock step).
fn review_wait_newer(step: u8) -> String {
    format!(
        "WHERE excluded.read_ms >= review_wait_reads.read_ms
           OR review_wait_reads.read_ms > excluded.read_ms + ?{step}"
    )
}

/// Store a whole read of a repo's merged PRs (#891), in one transaction:
/// the window, and the PRs in place of the repo's stored ones. `false`:
/// a newer read is stored.
pub(super) fn record_review_waits(
    conn: &mut Connection,
    repo_db_id: u64,
    read: &ReviewWaitRead,
) -> Result<bool> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let repo = to_i64(repo_db_id, "repo ID")?;
    let written = tx
        .execute(
            &format!(
                "INSERT INTO review_wait_reads (repo_db_id, branch, read_ms, whole, from_ms, to_ms, error)
                 VALUES (?1, ?2, ?3, 1, ?4, ?5, NULL)
                 ON CONFLICT (repo_db_id) DO UPDATE SET
                   branch = excluded.branch, read_ms = excluded.read_ms, whole = 1,
                   from_ms = excluded.from_ms, to_ms = excluded.to_ms, error = NULL
                 {}",
                review_wait_newer(6)
            ),
            params![
                repo,
                read.branch,
                read.fetched_at_ms,
                read.from_ms,
                read.to_ms,
                CLOCK_STEP_MS
            ],
        )
        .map_err(|e| Error::cache("store a review wait read", e))?;
    if written == 0 {
        return Ok(false);
    }
    tx.execute("DELETE FROM review_wait_prs WHERE repo_db_id = ?1", [repo])
        .map_err(|e| Error::cache("drop a review wait read", e))?;
    {
        let mut row = tx
            .prepare_cached(
                "INSERT INTO review_wait_prs (repo_db_id, number, created_at_ms, merged_at_ms,
                   author_login, switches_json, switches_total, reviews_json, reviews_total)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (repo_db_id, number) DO NOTHING",
            )
            .map_err(|e| Error::cache("prepare review waits", e))?;
        for pr in &read.prs {
            let switches: Vec<serde_json::Value> = pr
                .switches
                .iter()
                .map(|s| {
                    serde_json::json!({
                        "kind": if s.ready { "ready" } else { "draft" },
                        "at_ms": s.at_ms,
                    })
                })
                .collect();
            let reviews: Vec<serde_json::Value> = pr
                .reviews
                .iter()
                .map(|r| {
                    serde_json::json!({
                        "login": r.login,
                        "kind": kind_param(r.login.as_deref(), r.kind),
                        "state": r.state,
                        "at_ms": r.at_ms,
                    })
                })
                .collect();
            row.execute(params![
                repo,
                to_i64(pr.number, "PR number")?,
                pr.created_at_ms,
                pr.merged_at_ms,
                pr.author.as_deref().filter(|a| !a.is_empty()),
                serde_json::Value::Array(switches).to_string(),
                to_i64(pr.switches_total, "event count")?,
                serde_json::Value::Array(reviews).to_string(),
                to_i64(pr.reviews_total, "review count")?,
            ])
            .map_err(|e| Error::cache(format!("store review wait of PR {}", pr.number), e))?;
        }
    }
    tx.commit()
        .map_err(|e| Error::cache("commit a review wait read", e))?;
    Ok(true)
}

/// A review wait read that failed or was partial (#891): the window is
/// not whole, with `code`. The PRs of the read before stay, unless they
/// are of another branch. `false`: a newer read is stored.
pub(super) fn record_review_waits_failed(
    conn: &mut Connection,
    repo_db_id: u64,
    branch: &str,
    code: &str,
    read_ms: i64,
) -> Result<bool> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| Error::cache("begin write", e))?;
    let repo = to_i64(repo_db_id, "repo ID")?;
    let written = tx
        .execute(
            &format!(
                "INSERT INTO review_wait_reads (repo_db_id, branch, read_ms, whole, error)
                 VALUES (?1, ?2, ?3, 0, ?4)
                 ON CONFLICT (repo_db_id) DO UPDATE SET
                   from_ms = CASE WHEN branch = excluded.branch THEN from_ms END,
                   to_ms = CASE WHEN branch = excluded.branch THEN to_ms END,
                   branch = excluded.branch, read_ms = excluded.read_ms, whole = 0,
                   error = excluded.error
                 {}",
                review_wait_newer(5)
            ),
            params![repo, branch, read_ms, code, CLOCK_STEP_MS],
        )
        .map_err(|e| Error::cache("store a failed review wait read", e))?;
    if written == 0 {
        return Ok(false);
    }
    tx.execute(
        "DELETE FROM review_wait_prs WHERE repo_db_id = ?1
           AND (SELECT from_ms FROM review_wait_reads WHERE repo_db_id = ?1) IS NULL",
        [repo],
    )
    .map_err(|e| Error::cache("drop review waits of another branch", e))?;
    tx.commit()
        .map_err(|e| Error::cache("commit a failed review wait read", e))?;
    Ok(true)
}
