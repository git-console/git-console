//! Review writes that need no diff (NEX-37): approve, request changes,
//! comment, reply, resolve, re-request review, draft and ready.
//!
//! A write goes in three steps, so nothing reaches the host by accident:
//! 1. `prepare`: the provider reads what the write depends on (the head
//!    commit, a pending review of the viewer, who reviewed). Checks that
//!    need no confirmation (your own PR, already a draft) fail here.
//! 2. The front-end shows the exact write and asks; the default is No.
//! 3. The provider sends it once, never retried. Then the PR is fetched
//!    again; the view shows what the host says, not a guess.
//!
//! Live checks on github.com (2026-09-25, sandbox repo):
//! - Approving or requesting changes on your own PR fails (UNPROCESSABLE).
//! - A second review while one is pending fails ("one pending review per
//!   pull request"): the pending review is submitted instead.
//! - A thread reply while a review is pending joins that review and stays
//!   hidden until it is submitted: the confirmation says so.
//! - `convertPullRequestToDraft` on a draft answers `null` with no error.
//!
//! Line comments (live, private sandbox repo, 2027-01-02):
//! - One `addPullRequestReview` with the event COMMENT and one thread
//!   sends the comment at once, or nothing: a line outside the diff fails
//!   ("Line could not be resolved") and leaves no empty review.
//! - It takes a context line by either side's number, a range across
//!   hunks, and a range from a removed line to an added one; the first
//!   line must come before the last.
//! - With a review pending it fails: the thread joins that review
//!   (`addPullRequestReviewThread`), by the line numbers of the PR's head
//!   now, not of the commit the review was started on. A line outside the
//!   diff then answers `thread: null` with no error.
//!
//! Merge, close, reopen and review requests (NEX-167, private sandbox
//! repo on the Free plan, 2026-10-07):
//! - `mergePullRequest` with an `expectedHeadOid` that is not the head
//!   fails ("Head branch was modified"); on a merged PR it fails ("Pull
//!   Request is not mergeable"); a method the repo turned off fails.
//! - `viewerDefaultMergeMethod` follows the allowed methods (SQUASH when
//!   only squash is on).
//! - `closePullRequest` on a closed PR and `reopenPullRequest` on an open
//!   one answer the PR with no error: gic refuses them before it asks.
//!   Reopening a merged PR fails ("Could not open the pull request.").
//! - `requestReviews` for the PR's author, or for a user without access,
//!   answers the PR with no error and requests nobody. So gic offers only
//!   people the repo can assign (`assignableUsers`).
//! - A private repo on the Free plan has no auto-merge (turning it on
//!   leaves it off) and no merge queue; both mutations then fail with the
//!   host's words.

use crate::diff::PrDiff;
use crate::merge::{Blocker, Verdict};
use crate::web::DiffLine;
use gic_proto::{PrId, PrRef, PrState, ReviewDecision};

/// What reviewers with write access said last (NEX-151): GitHub's
/// `latestOpinionatedReviews`, counted. Each reviewer counts once, with
/// their last approval or change request; a later comment does not
/// replace it (`latestReviews` does).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opinions {
    pub approved: u64,
    pub changes_requested: u64,
    /// Of those, the ones by bots, as GitHub types each author; the rest
    /// are by users (NEX-237). `None`: not known (an author GitHub gave
    /// no type for, or read before gic asked).
    pub bots: Option<Bots>,
}

/// Approvals and change requests by accounts GitHub types `Bot`
/// (NEX-237). Copilot code review can approve (2026-09-01), and GitHub
/// gave `reviewDecision: APPROVED` with a Copilot approval alone
/// (kyverno/kyverno#18298).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bots {
    pub approved: u64,
    pub changes_requested: u64,
}

impl Opinions {
    /// Approvals by people: `None` when not known.
    pub fn approved_by_people(&self) -> Option<u64> {
        self.bots.map(|b| self.approved.saturating_sub(b.approved))
    }

    /// Change requests by people: `None` when not known.
    pub fn changes_requested_by_people(&self) -> Option<u64> {
        self.bots
            .map(|b| self.changes_requested.saturating_sub(b.changes_requested))
    }

    /// The approvals that make "approved" where GitHub gives no decision
    /// (NEX-168), which is gic's own reading, not GitHub's verdict:
    /// people's when the kinds are known, else all (NEX-237).
    pub fn approved_counted(&self) -> u64 {
        self.approved_by_people().unwrap_or(self.approved)
    }

    /// Every approval is a bot's (NEX-237): known, and no person approved.
    pub fn only_bots_approved(&self) -> bool {
        self.approved > 0 && self.approved_by_people() == Some(0)
    }

    /// Counts approvals and change requests from each latest opinion's
    /// state and author kind. Other states count for nothing: the caller
    /// refuses states new to gic first.
    pub fn count<'a>(list: impl IntoIterator<Item = (&'a str, gic_proto::AuthorKind)>) -> Self {
        use gic_proto::AuthorKind;
        let mut o = Opinions {
            approved: 0,
            changes_requested: 0,
            bots: Some(Bots {
                approved: 0,
                changes_requested: 0,
            }),
        };
        for (state, kind) in list {
            let (all, bots): (&mut u64, fn(&mut Bots) -> &mut u64) = match state {
                "APPROVED" => (&mut o.approved, |b| &mut b.approved),
                "CHANGES_REQUESTED" => (&mut o.changes_requested, |b| &mut b.changes_requested),
                _ => continue,
            };
            *all += 1;
            match kind {
                AuthorKind::Bot => {
                    if let Some(b) = o.bots.as_mut() {
                        *bots(b) += 1;
                    }
                }
                AuthorKind::User => {}
                AuthorKind::Unknown => o.bots = None,
            }
        }
        o
    }
}

/// The review state to show (NEX-151). GitHub's `reviewDecision` is
/// `null` when the base asks for no approval, also after approvals; it was
/// also `null` on a PR that a ruleset blocked
/// (hashgraph-online/hol-guard#3537). So `null` alone never means "no
/// review required".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewNow {
    /// Not read, or an answer gic cannot read.
    Unknown,
    /// GitHub's review decision.
    Decision(ReviewDecision),
    /// GitHub gives no decision; what reviewers said.
    NoDecision(Opinions),
}

/// The viewer's latest submitted review of a PR (NEX-38): the commit it
/// was made on and when. Pending reviews do not count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewedAt {
    pub commit_oid: String,
    pub submitted_at_ms: i64,
}

/// What changed since my latest review of a PR (NEX-261, founder
/// 2026-11-02), from one read for the PR's head and that review. GitHub
/// has no event for a plain push: commits are counted, and force pushes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Since {
    /// Commits after the reviewed one. `None`: it is not among the PR's
    /// last 100 commits: a force push rewrote it, or the PR has more.
    pub commits: Option<u64>,
    /// Force pushes after my review.
    pub forced: u64,
    /// The host holds older force pushes than those read, and every one
    /// read is after my review: there are more than `forced`.
    pub forced_more: bool,
    /// My latest review is dismissed.
    pub dismissed: Option<Dismissal>,
}

/// How my latest review was dismissed, from its event. `None`: the
/// event was not among those read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dismissal {
    /// It was an approval.
    pub was_approval: Option<bool>,
    /// A push made it stale (GitHub's "dismiss stale approvals").
    pub by_push: Option<bool>,
}

/// One commit after the reviewed one.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CommitLine {
    pub oid: String,
    pub headline: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FileChangeKind {
    Added,
    Modified,
    Removed,
}

/// One path that differs between the reviewed commit and the head. A whole
/// directory added or removed is one entry with `dir` set.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileChange {
    pub path: String,
    pub kind: FileChangeKind,
    pub dir: bool,
    /// Whether the path is in the PR's own diff (NEX-60). `Some(false)`:
    /// the change came from the base branch, or the PR reverted it.
    /// `None` when the host's answer cannot tell; rows stored before
    /// NEX-60 read as `None`.
    #[serde(default)]
    pub in_pr: Option<bool>,
}

/// What changed between the viewer's last review and the head (NEX-38).
/// It depends only on the two commits, which never change, so it is
/// stored once per pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinceReview {
    pub reviewed: ReviewedAt,
    pub head_oid: String,
    /// Commits after the reviewed one, oldest first. `None` when the
    /// reviewed commit is no longer among the PR's last 100 commits: after
    /// a force push, or on a very long PR.
    pub new_commits: Option<Vec<CommitLine>>,
    /// Force pushes after the review.
    pub force_pushes: u64,
    /// `false` when the host no longer has the reviewed commit: the files
    /// cannot be compared.
    pub reviewed_found: bool,
    pub files: Vec<FileChange>,
    /// `false` when the file list stopped at a limit.
    pub files_complete: bool,
}

/// Something GitHub dates `at_ms`, written by `by`, is new after
/// `since_ms`: dated after it, and not written by the viewer (`me`). A
/// time not known is never new; with no viewer known, everyone counts.
pub fn is_new(at_ms: Option<i64>, by: Option<&str>, since_ms: i64, me: Option<&str>) -> bool {
    at_ms.is_some_and(|at| at > since_ms) && (me.is_none() || by != me)
}

/// Whether thread `th` is new after `since_ms`, by `is_new`: its first
/// comment is. A review comment is dated when GitHub sent it
/// (`CommentRecord::sent_at_ms`, NEX-318), not when it was drafted. A
/// thread that is not new can hold new replies, also one the viewer
/// started: a reply by another to it is news to the viewer.
pub fn thread_is_new(th: &crate::cache::ThreadRecord, since_ms: i64, me: Option<&str>) -> bool {
    th.comments.first().is_some_and(|c| {
        is_new(
            Some(c.sent_at_ms()),
            c.author_login.as_deref(),
            since_ms,
            me,
        )
    })
}

/// Threads started and replies written by others after `since_ms`, from
/// the stored threads: (new threads, new replies in threads that are not
/// new), by `is_new`. A thread cut by the host counts only the comments
/// it holds.
pub fn activity_since(
    threads: &[crate::cache::ThreadRecord],
    since_ms: i64,
    me: Option<&str>,
) -> (usize, usize) {
    let mut new_threads = 0;
    let mut new_replies = 0;
    for th in threads {
        if thread_is_new(th, since_ms, me) {
            new_threads += 1;
        } else {
            new_replies += new_replies_in(th, since_ms, me);
        }
    }
    (new_threads, new_replies)
}

/// The replies in thread `th` that are new after `since_ms`, by
/// `is_new`, when the thread itself is not new: a resolved thread's row
/// counts them (NEX-315).
pub fn new_replies_in(th: &crate::cache::ThreadRecord, since_ms: i64, me: Option<&str>) -> usize {
    th.comments
        .iter()
        .filter(|c| {
            is_new(
                Some(c.sent_at_ms()),
                c.author_login.as_deref(),
                since_ms,
                me,
            )
        })
        .count()
}

/// Whether an open thread waits on the viewer's reply (NEX-161): another
/// person wrote its last sent comment, and the viewer wrote in it before
/// or opened the PR (`author`). A pending comment (the viewer's unsent
/// review) is not sent. `None` when gic cannot tell: the viewer is not
/// known, or the host cut the thread, so its last comment may be missing.
pub fn waits_on_me(
    th: &crate::cache::ThreadRecord,
    me: Option<&str>,
    author: Option<&str>,
) -> Option<bool> {
    let me = me?;
    if th.is_resolved {
        return Some(false);
    }
    if th.comments_total > th.comments.len() as u64 {
        return None;
    }
    let sent: Vec<&crate::cache::CommentRecord> = th
        .comments
        .iter()
        .filter(|c| c.state.as_deref() != Some("PENDING"))
        .collect();
    let Some(last) = sent.last() else {
        return Some(false);
    };
    let mine = |c: &crate::cache::CommentRecord| c.author_login.as_deref() == Some(me);
    let involved = author == Some(me) || sent.iter().any(|c| mine(c));
    Some(involved && !mine(last))
}

/// What to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WriteKind {
    Approve,
    RequestChanges,
    /// A comment on the PR (not on a line).
    Comment,
    /// A comment on lines of the PR's diff (`WriteTarget::place`): it
    /// starts a review thread.
    LineComment,
    Reply,
    Resolve,
    Unresolve,
    /// Draft to ready for review.
    Ready,
    /// Ready to draft.
    Draft,
    /// Ask someone for a review: a past reviewer again, or anyone the
    /// repo can assign (NEX-167).
    RequestReview,
    /// Merge the PR the repo's way (NEX-167): see [`merge_how`].
    Merge,
    Close,
    Reopen,
}

impl WriteKind {
    /// Whether the write needs a text the user writes.
    pub fn needs_body(self) -> bool {
        matches!(
            self,
            Self::RequestChanges | Self::Comment | Self::LineComment | Self::Reply
        )
    }

    /// Whether it acts on one review thread.
    pub fn on_thread(self) -> bool {
        matches!(self, Self::Reply | Self::Resolve | Self::Unresolve)
    }

    /// The verb for the confirmation and the result.
    pub fn verb(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::RequestChanges => "request changes on",
            Self::Comment => "comment on",
            Self::LineComment => "comment on the diff of",
            Self::Reply => "reply to a thread on",
            Self::Resolve => "resolve a thread on",
            Self::Unresolve => "unresolve a thread on",
            Self::Ready => "mark ready for review",
            Self::Draft => "convert to draft",
            Self::RequestReview => "request a review on",
            Self::Merge => "merge",
            Self::Close => "close",
            Self::Reopen => "reopen",
        }
    }
}

/// A merge method, as GitHub names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub const ALL: [Self; 3] = [Self::Merge, Self::Squash, Self::Rebase];

    /// GitHub's name: `MERGE`, `SQUASH` or `REBASE`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "MERGE",
            Self::Squash => "SQUASH",
            Self::Rebase => "REBASE",
        }
    }

    /// `None` for a name new to gic.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.as_str() == s)
    }

    /// The method in words: "a merge commit".
    pub fn words(self) -> &'static str {
        match self {
            Self::Merge => "a merge commit",
            Self::Squash => "a squash merge",
            Self::Rebase => "a rebase merge",
        }
    }
}

/// How a repo lets this PR merge, read just before the write (NEX-167).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeContext {
    /// The branch the merge goes into (host text). The PR's author can
    /// change it while the head stays the same, and GitHub takes no
    /// expected base with a merge.
    pub base: String,
    /// The base branch has a merge queue (`isMergeQueueEnabled`).
    pub queue: bool,
    /// The PR is in the merge queue now.
    pub in_queue: bool,
    /// Auto-merge is on for the PR now.
    pub auto_merge_on: bool,
    /// The repo allows auto-merge (`autoMergeAllowed`).
    pub auto_merge_allowed: bool,
    /// The viewer may turn it on (`viewerCanEnableAutoMerge`).
    pub can_auto_merge: bool,
    /// `viewerDefaultMergeMethod`: the viewer's last method, or the repo's
    /// default. `None`: a value new to gic.
    pub default_method: Option<MergeMethod>,
    /// The methods the repo allows.
    pub allowed: Vec<MergeMethod>,
    /// The host has no native stacks (GitHub Enterprise Server, NEX-193),
    /// so no PR on it is in one. The PR's stack stays unknown in the
    /// cache; only the merge rule for stacks (NEX-192) may read this.
    pub no_stacks: bool,
}

/// The PR's merge line for one head (NEX-79), from the PR as read just
/// before the write. Core sets it; a provider leaves it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeLine {
    /// The head the PR's row holds; the line is for this head.
    pub head: Option<String>,
    pub verdict: Verdict,
    pub blockers: Vec<Blocker>,
    /// gic saw every blocker it can know (`merge::sees_all`, NEX-180).
    pub sees_all: bool,
    /// The PR is a layer of a native stack (NEX-39); `None`: not read.
    pub in_stack: Option<bool>,
}

impl MergeLine {
    /// The line of a stored PR (`merge::of`).
    pub fn of(pr: &crate::cache::PrView) -> Self {
        let (verdict, blockers) = crate::merge::of(&pr.summary, pr.detail.as_ref());
        Self {
            head: pr.summary.details.as_ref().and_then(|d| d.head_sha.clone()),
            verdict,
            blockers,
            sees_all: crate::merge::sees_all(&pr.summary, pr.detail.as_ref()),
            in_stack: pr
                .summary
                .details
                .as_ref()
                .and_then(|d| d.stack.as_ref())
                .map(Option::is_some),
        }
    }
}

/// How a merge goes (NEX-167).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MergeHow {
    /// Add it to its base's merge queue (`enqueuePullRequest`).
    Queue,
    /// Turn on auto-merge (`enablePullRequestAutoMerge`): GitHub merges it
    /// when its required checks pass.
    Auto(MergeMethod),
    /// Merge it now (`mergePullRequest`).
    Now(MergeMethod),
}

impl MergeHow {
    /// The stable code, for records.
    pub fn code(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Auto(_) => "auto_merge",
            Self::Now(_) => "merge",
        }
    }

    pub fn method(self) -> Option<MergeMethod> {
        match self {
            Self::Queue => None,
            Self::Auto(m) | Self::Now(m) => Some(m),
        }
    }
}

/// How the PR merges, or why it cannot (NEX-167). Only when the merge
/// line says "ready": then the merge queue when the base has one, else a
/// merge now. The one exception: a PR that waits only for required checks
/// that still run gets auto-merge when the repo allows it, so GitHub
/// merges it after they pass, never before. gic must see every blocker it
/// can know for that (NEX-180): else a review it cannot see may hold the
/// merge too. Nothing gic does not know for this head counts as ready.
pub fn merge_how(ctx: &WriteContext) -> Result<MergeHow, String> {
    match ctx.state {
        Some(PrState::Open) => {}
        Some(PrState::Merged) => return Err("the PR is merged already".into()),
        Some(PrState::Closed) => return Err("the PR is closed".into()),
        None => return Err("gic could not read whether the PR is open".into()),
    }
    let Some(m) = &ctx.merge else {
        return Err("gic could not read how this repo merges".into());
    };
    if m.in_queue {
        return Err("the PR is in the merge queue already".into());
    }
    if m.auto_merge_on {
        return Err("auto-merge is on already: GitHub merges it when its checks pass".into());
    }
    let Some(line) = &ctx.line else {
        return Err("gic could not read the PR's merge line".into());
    };
    if line.head.as_deref() != Some(ctx.head_oid.as_str()) {
        return Err(
            "the merge line is for another head than GitHub's now: read the PR again (r)".into(),
        );
    }
    // GitHub merges a stack only through its asynchronous REST merge API,
    // and answers the merge mutations with UNPROCESSABLE (NEX-192, seen
    // live on 2026-10-19).
    match line.in_stack {
        Some(false) => {}
        // GitHub Enterprise Server has no stacks, so gic never reads one
        // there; the stack stays unknown, but no stack can block (NEX-193).
        None if m.no_stacks => {}
        Some(true) => {
            return Err(
                "GitHub merges a PR in a stack only through its new merge API, \
                        which gic does not use yet: merge it in the browser"
                    .into(),
            );
        }
        None => {
            return Err(
                "gic could not read whether the PR is in a stack: read the PR again".into(),
            );
        }
    }
    let said = crate::merge::words(&line.verdict, &line.blockers);
    let method = || {
        m.default_method
            .filter(|d| m.allowed.contains(d))
            .or_else(|| MergeMethod::ALL.into_iter().find(|x| m.allowed.contains(x)))
            .ok_or_else(|| "the repo allows no merge method gic knows".to_owned())
    };
    match &line.verdict {
        Verdict::Ready if m.queue => Ok(MergeHow::Queue),
        Verdict::Ready => Ok(MergeHow::Now(method()?)),
        Verdict::Blocked
            if !line.blockers.is_empty()
                && line
                    .blockers
                    .iter()
                    .all(|b| matches!(b, Blocker::RequiredChecksPending(_))) =>
        {
            if !line.sees_all {
                Err(format!(
                    "{said}; gic cannot see every requirement of this PR, so it does not \
                     turn on auto-merge: try again when they pass"
                ))
            } else if m.auto_merge_allowed && m.can_auto_merge {
                Ok(MergeHow::Auto(method()?))
            } else {
                Err(format!(
                    "{said}; auto-merge is off for you on this repo, so gic cannot wait \
                     for them: try again when they pass"
                ))
            }
        }
        Verdict::Unknown | Verdict::NotRead => Err(format!("{said}; try again in a few seconds")),
        _ => Err(said),
    }
}

/// The PR (and thread) a write acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteTarget {
    pub pr: PrId,
    pub pr_ref: PrRef,
    /// The host's node ID of the PR.
    pub node_id: String,
    /// The thread's node ID, for thread writes.
    pub thread: Option<String>,
    /// The lines a [`WriteKind::LineComment`] is on.
    pub place: Option<Place>,
    /// The head commit the user saw when choosing the write (NEX-60): the
    /// confirmation says if the PR moved since.
    pub seen_head: Option<String>,
}

/// Lines of one file of the PR's own diff, for a new comment. Made only by
/// [`place`], which finds them in the diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The file's path at the head (host text).
    pub path: String,
    /// The first line of a range; `None`: one line.
    pub start: Option<DiffLine>,
    /// The line, or the last one of a range.
    pub line: DiffLine,
    /// The lines as the diff has them, with their sign (host text): the
    /// first [`PLACE_CODE`].
    pub code: Vec<String>,
    /// How many lines of the diff it covers.
    pub lines: usize,
}

/// The lines of code a confirmation shows at most.
pub const PLACE_CODE: usize = 4;

impl Place {
    /// "src/lib.rs, line 42", "src/lib.rs, lines 40 to 42", and for a
    /// line the PR removes "src/lib.rs, old line 12".
    pub fn words(&self) -> String {
        let path = crate::text::clean(&self.path);
        match (self.start, self.line) {
            (None, DiffLine::New(n)) => format!("{path}, line {n}"),
            (None, DiffLine::Old(n)) => format!("{path}, old line {n}"),
            (Some(DiffLine::New(a)), DiffLine::New(b)) => format!("{path}, lines {a} to {b}"),
            (Some(DiffLine::Old(a)), DiffLine::Old(b)) => format!("{path}, old lines {a} to {b}"),
            (Some(DiffLine::Old(a)), DiffLine::New(b)) => {
                format!("{path}, old line {a} to line {b}")
            }
            (Some(DiffLine::New(a)), DiffLine::Old(b)) => {
                format!("{path}, line {a} to old line {b}")
            }
        }
    }

    /// The place as an ID's part: the path and both lines with their side.
    pub fn key(&self) -> String {
        let end = |l: DiffLine| match l {
            DiffLine::Old(n) => format!("old {n}"),
            DiffLine::New(n) => format!("new {n}"),
        };
        format!(
            "{} {} {}",
            self.start.map_or("one line".into(), end),
            end(self.line),
            self.path
        )
    }
}

/// Lines `start` to `line` of `path` in `diff`, or why GitHub would not
/// take a comment there: it takes only lines the diff shows.
pub fn place(
    diff: &PrDiff,
    path: &str,
    start: Option<DiffLine>,
    line: DiffLine,
) -> Result<Place, String> {
    let shown = crate::text::clean(path);
    let Some(file) = diff.files.iter().find(|f| f.path == path) else {
        return Err(if diff.complete() {
            format!("the PR does not change {shown}")
        } else {
            format!(
                "{shown} is not among the {} of {} changed files that GitHub lists",
                diff.files.len(),
                diff.files_total
            )
        });
    };
    let Some(patch) = &file.patch else {
        let why = file.no_patch_reason().unwrap_or_default();
        return Err(format!("the diff shows no line of {shown}: {why}"));
    };
    let hunks = crate::diff::parse_patch(patch).map_err(|e| {
        // The error can quote the patch.
        let why = crate::text::clean(&e.to_string());
        format!("gic cannot read the diff of {shown}: {why}")
    })?;
    let all: Vec<&crate::diff::DiffLine> = hunks.iter().flat_map(|h| &h.lines).collect();
    let find = |want: DiffLine| {
        all.iter()
            .position(|l| match want {
                DiffLine::Old(n) => l.old == Some(n),
                DiffLine::New(n) => l.new == Some(n),
            })
            .ok_or_else(|| {
                let (n, side) = match want {
                    DiffLine::Old(n) => (n, "old line"),
                    DiffLine::New(n) => (n, "line"),
                };
                let spans = hunks
                    .iter()
                    .filter_map(|h| crate::diff::Span::of(&h.header));
                let shows: Vec<String> = spans
                    .filter_map(|s| {
                        let (len, from, to) = match want {
                            DiffLine::Old(_) => (s.old_len, s.old_start, s.old_end()),
                            DiffLine::New(_) => (s.new_len, s.new_start, s.new_end()),
                        };
                        (len > 0).then(|| format!("{from} to {to}"))
                    })
                    .collect();
                let (list, more) = match shows.len() {
                    0 => ("none".to_owned(), String::new()),
                    n if n > 8 => (shows[..8].join(", "), format!(" and {} more parts", n - 8)),
                    _ => (shows.join(", "), String::new()),
                };
                format!(
                    "{side} {n} of {shown} is not in the diff, and GitHub takes a comment only \
                     on lines it shows ({side}s {list}{more})"
                )
            })
    };
    let last = find(line)?;
    let first = start.map(find).transpose()?.unwrap_or(last);
    if first > last {
        return Err("the range ends before it starts".into());
    }
    let covered: Vec<&&crate::diff::DiffLine> = all[first..=last]
        .iter()
        .filter(|l| l.kind != crate::diff::LineKind::NoNewline)
        .collect();
    let code = covered
        .iter()
        .take(PLACE_CODE)
        .map(|l| {
            let sign = match l.kind {
                crate::diff::LineKind::Added => '+',
                crate::diff::LineKind::Removed => '-',
                _ => ' ',
            };
            format!("{sign}{}", l.text)
        })
        .collect();
    Ok(Place {
        path: path.to_owned(),
        // A range of one line is that line.
        start: start.filter(|_| first < last),
        line,
        code,
        lines: covered.len(),
    })
}

/// The viewer's review that is pending on the host (started on the web,
/// not submitted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingReview {
    pub id: String,
    /// Comments in it, as the host reported.
    pub comments: u64,
    /// The commit it was started on: submitting it reviews that commit.
    pub commit_oid: Option<String>,
}

/// A user who reviewed the PR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reviewer {
    pub login: String,
    /// The host's node ID of the user.
    pub id: String,
}

/// What a write depends on, read from the host just before it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WriteContext {
    /// The PR's head commit: a review is sent for exactly this commit, and
    /// a merge only while it is the head (`expectedHeadOid`).
    pub head_oid: String,
    pub viewer_is_author: bool,
    pub is_draft: bool,
    pub pending: Option<PendingReview>,
    /// Users with a submitted review, except the viewer and the author.
    pub reviewers: Vec<Reviewer>,
    /// Open, closed or merged; `None`: not read.
    pub state: Option<PrState>,
    /// How the repo lets it merge; `None`: not read.
    pub merge: Option<MergeContext>,
    /// The merge line for the head, set by core after it read the PR
    /// (NEX-167). `None`: not read; a merge is then refused.
    pub line: Option<MergeLine>,
    /// Other people who can be asked for a review: users the repo can
    /// assign, except the viewer, the author and `reviewers` (NEX-167).
    /// `propose` puts the people of `path_reviewers` first, in its order;
    /// the others keep the host's order.
    pub candidates: Vec<Reviewer>,
    /// Users the repo can assign that gic did not read: the host cut the
    /// list (100 a page). 0 when it read them all.
    pub candidates_more: u64,
    /// Who reviewed merged PRs that touched the PR's files, from stored
    /// history (#676). `None`: not read (only `R` reads it).
    pub path_reviewers: Option<PathReviewers>,
}

impl WriteContext {
    /// Everyone who can be asked for a review: past reviewers first.
    pub fn askable(&self) -> impl Iterator<Item = &Reviewer> {
        self.reviewers.iter().chain(&self.candidates)
    }

    /// How many of the PR's files `r` reviewed in stored merged PRs, when
    /// `path_reviewers` proposes them.
    pub fn path_files(&self, r: &Reviewer) -> Option<u64> {
        match &self.path_reviewers {
            Some(PathReviewers::Known { people, .. }) => people
                .iter()
                .find(|p| p.login.eq_ignore_ascii_case(&r.login))
                .map(|p| p.files),
            _ => None,
        }
    }
}

/// What the cache holds on who reviewed a PR's files before (#676): the
/// reviews of merged PRs that touched them, as the path x-ray stored them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathHistory {
    /// No merged PRs of the repo are stored: who reviewed the files is
    /// not known.
    NoHistory,
    /// The PR's files are not stored for its head: not known.
    NoFiles,
    Read {
        /// The stored window starts here: only PRs merged since count.
        from_ms: i64,
        /// The PR's files asked about (its first `PATH_FILES`).
        files: u64,
        /// The PR's files as the host counts them.
        files_total: u64,
        /// The PR's author, as stored.
        author: Option<String>,
        /// Each person, in `propose`'s order.
        people: Vec<PathReviewer>,
    },
}

/// The PR's files a proposal asks about at most: one bounded read.
pub const PATH_FILES: usize = 100;

/// One person who reviewed merged PRs that touched the PR's files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathReviewer {
    pub login: String,
    /// The PR's files that such a merged PR listed. A count, not a score.
    pub files: u64,
    /// Their latest review of such a PR; `None`: no time stored.
    pub last_at_ms: Option<i64>,
}

/// The proposal the `R` picker shows (#676).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathReviewers {
    NoHistory,
    NoFiles,
    /// The stored history could not be read: why.
    Unreadable(String),
    Known {
        from_ms: i64,
        files: u64,
        files_total: u64,
        /// The askable people who reviewed its files, past reviewers of
        /// the PR too: most files first, then the latest review, then
        /// the login. Never by how fast they reviewed.
        people: Vec<PathReviewer>,
        /// People who reviewed its files but cannot be asked: the repo
        /// cannot assign them, or gic did not read them.
        left_out: u64,
    },
}

/// The order of a proposal: most of the PR's files first, then the latest
/// review, then the login. Speed never counts.
pub fn path_order(people: &mut [PathReviewer]) {
    people.sort_by(|a, b| {
        b.files
            .cmp(&a.files)
            .then_with(|| b.last_at_ms.cmp(&a.last_at_ms))
            .then_with(|| {
                a.login
                    .to_ascii_lowercase()
                    .cmp(&b.login.to_ascii_lowercase())
            })
    });
}

/// Put the stored history into `ctx` (#676): the askable people who
/// reviewed the PR's files, first among the candidates. The viewer and
/// the PR's author are never proposed nor counted as left out. Past
/// reviewers of the PR stay first.
pub fn propose(ctx: &mut WriteContext, read: crate::Result<PathHistory>, viewer: &str) {
    let proposal = match read {
        Err(e) => PathReviewers::Unreadable(e.to_string()),
        Ok(PathHistory::NoHistory) => PathReviewers::NoHistory,
        Ok(PathHistory::NoFiles) => PathReviewers::NoFiles,
        Ok(PathHistory::Read {
            from_ms,
            files,
            files_total,
            author,
            people,
        }) => {
            let is = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
            let mut proposed = Vec::new();
            let mut left_out = 0;
            for p in people {
                if is(&p.login, viewer) || author.as_deref().is_some_and(|a| is(a, &p.login)) {
                    continue;
                }
                if ctx.askable().any(|r| is(&r.login, &p.login)) {
                    proposed.push(p);
                } else {
                    left_out += 1;
                }
            }
            // A stable sort: the others keep the host's order.
            let rank = |r: &Reviewer| {
                proposed
                    .iter()
                    .position(|p| is(&p.login, &r.login))
                    .unwrap_or(usize::MAX)
            };
            ctx.candidates.sort_by_key(rank);
            PathReviewers::Known {
                from_ms,
                files,
                files_total,
                people: proposed,
                left_out,
            }
        }
    };
    ctx.path_reviewers = Some(proposal);
}

/// One write, ready to send after the user confirms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Write {
    pub target: WriteTarget,
    pub kind: WriteKind,
    pub context: WriteContext,
    pub body: Option<String>,
    /// Odd spaces `check_body` made plain spaces in `body` (NEX-242): the
    /// confirmation says how many.
    pub spaces_replaced: usize,
    /// For `RequestReview`.
    pub reviewer: Option<Reviewer>,
}

/// Longest body we send. GitHub allows 65,536 characters.
pub const MAX_BODY_CHARS: usize = 65_536;

/// Why a write cannot go ahead, before anything is asked. `None`: it can.
pub fn refusal(kind: WriteKind, ctx: &WriteContext) -> Option<String> {
    match kind {
        WriteKind::Approve if ctx.viewer_is_author => {
            Some("you cannot approve your own pull request".into())
        }
        WriteKind::RequestChanges if ctx.viewer_is_author => {
            Some("you cannot request changes on your own pull request".into())
        }
        WriteKind::Ready if !ctx.is_draft => Some("the PR is already ready for review".into()),
        WriteKind::Draft if ctx.is_draft => Some("the PR is already a draft".into()),
        WriteKind::RequestReview if ctx.askable().next().is_none() => {
            Some("nobody else can be asked for a review on this PR".into())
        }
        WriteKind::Merge => merge_how(ctx).err(),
        WriteKind::Close => match ctx.state {
            Some(PrState::Closed) => Some("the PR is closed already".into()),
            Some(PrState::Merged) => Some("the PR is merged".into()),
            _ => None,
        },
        WriteKind::Reopen => match ctx.state {
            Some(PrState::Open) => Some("the PR is open".into()),
            Some(PrState::Merged) => Some("a merged PR cannot be reopened".into()),
            _ => None,
        },
        _ => None,
    }
}

/// Why a resolve or an unresolve of the stored thread `t` cannot go
/// ahead. `None`: it can, or the kind is not one of the two. GitHub
/// gives one permission for each direction: a resolved thread says
/// `viewerCanResolve: false` and `viewerCanUnresolve: true` (NEX-199).
/// An unknown permission (stored before it was asked) refuses nothing.
pub fn thread_refusal(kind: WriteKind, t: &crate::cache::ThreadRecord) -> Option<String> {
    match kind {
        WriteKind::Resolve if t.is_resolved => Some("the thread is already resolved".into()),
        WriteKind::Unresolve if !t.is_resolved => Some("the thread is not resolved".into()),
        WriteKind::Resolve if t.viewer_can_resolve == Some(false) => {
            Some("GitHub does not let you resolve this thread".into())
        }
        WriteKind::Unresolve if t.viewer_can_unresolve == Some(false) => {
            Some("GitHub does not let you unresolve this thread".into())
        }
        _ => None,
    }
}

/// A body as it is sent (`check_body`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Body {
    pub text: String,
    /// Odd spaces made plain spaces (NEX-242).
    pub spaces_replaced: usize,
}

/// A body the host will take: not blank, not too long, and nothing in it
/// that a person cannot see (NEX-230: text hidden in Unicode Tags or bidi
/// and zero-width characters reaches GitHub as it is, and a model reads
/// it there). Spaces other than U+0020 (`text::odd_space`: no-break,
/// narrow no-break, ideographic …) become U+0020 and are counted
/// (founder, 2026-10-25, NEX-242): each shows as a gap, so a person
/// typed or pasted a space, but a mix of them carries bits. Returns the
/// text to send.
pub fn check_body(text: &str) -> Result<Body, String> {
    let text = text.trim_end();
    if text.trim().is_empty() {
        return Err("the text is empty; nothing was sent".into());
    }
    let mut spaces_replaced = 0;
    let text: String = text
        .chars()
        .map(|c| {
            if crate::text::odd_space(c) {
                spaces_replaced += 1;
                ' '
            } else {
                c
            }
        })
        .collect();
    if let Some((at, c)) = crate::text::hidden_in_sent_text(&text) {
        return Err(format!(
            "the text holds a character that does not show (U+{:04X}, character {at}): \
             remove it",
            c as u32
        ));
    }
    let n = text.chars().count();
    if n > MAX_BODY_CHARS {
        return Err(format!(
            "the text has {n} characters; GitHub takes at most {MAX_BODY_CHARS}"
        ));
    }
    Ok(Body {
        text,
        spaces_replaced,
    })
}

/// The lines of the confirmation: the exact action, the target, the head
/// commit, and what the host will do beyond the obvious.
pub fn describe(w: &Write) -> Vec<String> {
    let short = |oid: &str| oid.chars().take(12).collect::<String>();
    let mut lines = vec![format!("{} {}", capitalize(w.kind.verb()), w.target.pr_ref)];
    let submits_pending = w.context.pending.is_some()
        && matches!(w.kind, WriteKind::Approve | WriteKind::RequestChanges);
    match (&w.context.pending, submits_pending) {
        // GitHub keeps the commit a pending review was started on.
        (Some(p), true) => lines.push(match &p.commit_oid {
            Some(c) => format!("on commit {} (your pending review's)", short(c)),
            None => "on the commit of your pending review".into(),
        }),
        _ => lines.push(format!("head commit {}", short(&w.context.head_oid))),
    }
    if let Some(seen) = &w.target.seen_head
        && *seen != w.context.head_oid
    {
        lines.push(format!(
            "The PR has new commits since you looked ({}..{}).",
            short(seen),
            short(&w.context.head_oid)
        ));
    }
    if let Some(place) = &w.target.place {
        lines.push(place.words());
        let clean = |l: &String| format!("  {}", crate::text::clean(l));
        lines.extend(place.code.iter().map(clean));
        if place.lines > place.code.len() {
            lines.push(match place.lines - place.code.len() {
                1 => "  and 1 more line".into(),
                n => format!("  and {n} more lines"),
            });
        }
    }
    if let Some(r) = &w.reviewer {
        lines.push(format!("reviewer {}", r.login));
    }
    if w.kind == WriteKind::Merge
        && let Ok(how) = merge_how(&w.context)
    {
        if let Some(m) = &w.context.merge {
            lines.push(format!("into base branch {}", crate::text::clean(&m.base)));
        }
        lines.push(match how {
            MergeHow::Queue => {
                "This adds it to the merge queue of its base branch; the queue merges it."
                    .to_owned()
            }
            MergeHow::Auto(m) => format!(
                "This turns on auto-merge with {}: GitHub merges it when its required \
                 checks pass.",
                m.words()
            ),
            MergeHow::Now(m) => format!("This merges it now, with {}.", m.words()),
        });
        lines.push("GitHub refuses it if the head commit changes first.".into());
    }
    match (&w.context.pending, w.kind) {
        (Some(p), WriteKind::Approve | WriteKind::RequestChanges) => lines.push(format!(
            "This submits your pending review from GitHub ({} comments) with it.",
            p.comments
        )),
        (Some(_), WriteKind::Reply) => lines.push(
            "You have a pending review on GitHub: this reply joins it and stays hidden \
             until you submit that review."
                .into(),
        ),
        (Some(_), WriteKind::LineComment) => lines.push(
            "You have a pending review on GitHub: this comment joins it and stays hidden \
             until you submit that review."
                .into(),
        ),
        _ => {}
    }
    match w.spaces_replaced {
        0 => {}
        1 => lines.push("1 odd space became a plain space".into()),
        n => lines.push(format!("{n} odd spaces became plain spaces")),
    }
    lines
}

/// The editor for bodies, in gh's order (NEX-245; gh's
/// `cmdutil.DetermineEditor` and `surveyext`): `GH_EDITOR`, gh's `editor`
/// setting, `GIT_EDITOR`, `VISUAL`, `EDITOR`, then `vi` (`notepad` on
/// Windows). gh's own default is nano; gic keeps vi, which every Unix
/// has, as git does. The value is split like a shell would (`code
/// --wait`); it is not run through a shell. `env` reads one variable;
/// `gh_setting` asks gh (`gh_editor`) and runs only when `GH_EDITOR` is
/// not set.
pub fn editor_command(
    env: impl Fn(&str) -> Option<String>,
    gh_setting: impl FnOnce() -> Option<String>,
) -> Result<Vec<String>, String> {
    let set = |v: &String| !v.trim().is_empty();
    let raw = env("GH_EDITOR")
        .filter(set)
        .or_else(|| gh_setting().filter(set))
        .or_else(|| {
            ["GIT_EDITOR", "VISUAL", "EDITOR"]
                .into_iter()
                .filter_map(&env)
                .find(set)
        })
        .unwrap_or_else(|| if cfg!(windows) { "notepad" } else { "vi" }.into());
    match crate::child::words(&raw) {
        Some(words) if !words.is_empty() => Ok(words),
        _ => Err(format!("cannot read the editor command `{raw}`")),
    }
}

/// gh's `editor` setting (`gh config get editor`), read-only: gh runs
/// with telemetry off, for at most 5 s, and only its first 4 KiB of
/// output count. `None` when gh is missing, fails or has none set.
/// Blocks: call it off the UI loop.
pub fn gh_editor(gh: &std::ffi::OsStr) -> Option<String> {
    use crate::child::{self, Ended};
    let mut cmd = std::process::Command::new(child::program(gh).ok()?);
    cmd.args(["config", "get", "editor"])
        .env("GH_TELEMETRY", "0")
        .env("DO_NOT_TRACK", "1");
    match child::run(
        &mut cmd,
        None,
        Some(4096),
        std::time::Duration::from_secs(5),
    ) {
        Ok(Ended::Exited { status, stdout }) if status.success() => {
            let text = String::from_utf8(stdout).ok()?;
            let line = text.lines().next()?.trim();
            (!line.is_empty()).then(|| line.to_owned())
        }
        _ => None,
    }
}

/// Let the user write a text in `command` (from `editor_command`),
/// starting from `initial`. Blocks until the editor exits: call it from a
/// worker, with the terminal handed over. The text lives in a private
/// (0600) temporary file that is removed afterwards. An editor that exits
/// with an error sends nothing, as in git.
pub fn edit_text(command: &[String], initial: &str) -> Result<String, String> {
    let (program, args) = command
        .split_first()
        .ok_or_else(|| "no editor command".to_owned())?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let program_file = crate::child::program(program)
        .map_err(|e| format!("cannot start the editor `{program}`: {e}"))?;
    let path = std::env::temp_dir().join(format!("gic-{}-{nanos}.md", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let cannot = |what: &str, e: std::io::Error| format!("cannot {what} {}: {e}", path.display());
    opts.open(&path)
        .map_err(|e| cannot("write", e))
        .and_then(|mut f| {
            std::io::Write::write_all(&mut f, initial.as_bytes()).map_err(|e| {
                // Half a draft is no use to anyone.
                let _ = std::fs::remove_file(&path);
                cannot("write", e)
            })
        })?;
    let status = std::process::Command::new(program_file)
        .args(args)
        .arg(&path)
        .status();
    let text = std::fs::read_to_string(&path).map_err(|e| cannot("read", e));
    let _ = std::fs::remove_file(&path);
    match status {
        Err(e) => Err(format!("cannot start the editor `{program}`: {e}")),
        Ok(s) if !s.success() => Err(format!("the editor exited with {s}; nothing was sent")),
        Ok(_) => text,
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gic_proto::Host;

    fn ctx() -> WriteContext {
        WriteContext {
            head_oid: "0123456789abcdef".into(),
            viewer_is_author: false,
            is_draft: false,
            pending: None,
            reviewers: vec![],
            ..WriteContext::default()
        }
    }

    fn write(kind: WriteKind, ctx: WriteContext) -> Write {
        Write {
            target: WriteTarget {
                pr: PrId {
                    host: Host::github_com(),
                    repo_db_id: 1,
                    number: 7,
                },
                pr_ref: PrRef {
                    host: Host::github_com(),
                    full_name: "o/r".into(),
                    number: 7,
                },
                node_id: "PR_1".into(),
                thread: None,
                place: None,
                seen_head: None,
            },
            kind,
            context: ctx,
            body: None,
            spaces_replaced: 0,
            reviewer: None,
        }
    }

    /// The sandbox PR of 2027-01-02: two hunks, with lines 10 to 12
    /// replaced by two.
    fn sandbox_diff() -> PrDiff {
        let patch = "@@ -9,5 +9,4 @@ section\n line 9\n-line 10\n-line 11\n-line 12\n\
                     +line ten\n+line eleven\n line 13\n@@ -49,3 +48,3 @@\n line 49\n\
                     -line 50\n+line fifty\n line 51\n\\ No newline at end of file";
        let file = |path: &str, patch: Option<&str>| crate::diff::FileDiff {
            path: path.into(),
            previous_path: None,
            status: crate::diff::FileStatus::Modified,
            additions: 0,
            deletions: 0,
            patch: patch.map(str::to_owned),
            blob_oid: None,
        };
        PrDiff {
            head_oid: "h".into(),
            base_oid: "b".into(),
            base_ref: None,
            files: vec![file("lc.txt", Some(patch)), file("logo.png", None)],
            files_total: 2,
            fetched_at_ms: 0,
            blob_oids_known: true,
        }
    }

    /// A comment goes only on lines the diff shows, as GitHub takes them
    /// (each case live on the sandbox PR): a new, a removed or a context
    /// line, a range from the old side to the new one, also across hunks.
    #[test]
    fn a_place_is_found_in_the_diff() {
        use DiffLine::{New, Old};
        let d = sandbox_diff();
        let at = |start, line| place(&d, "lc.txt", start, line);
        let words = |start, line| at(start, line).unwrap().words();
        assert_eq!(words(None, New(10)), "lc.txt, line 10");
        assert_eq!(words(None, Old(12)), "lc.txt, old line 12");
        assert_eq!(at(None, New(9)).unwrap().code, [" line 9"]);
        assert_eq!(at(None, Old(9)).unwrap().code, [" line 9"]);
        let range = at(Some(New(10)), New(11)).unwrap();
        assert_eq!(range.words(), "lc.txt, lines 10 to 11");
        assert_eq!(range.code, ["+line ten", "+line eleven"]);
        let sides = at(Some(Old(11)), New(10)).unwrap();
        assert_eq!(sides.words(), "lc.txt, old line 11 to line 10");
        assert_eq!(sides.code, ["-line 11", "-line 12", "+line ten"]);
        // Across hunks, and past the note on the last line's end.
        let long = at(Some(New(9)), New(50)).unwrap();
        assert_eq!((long.lines, long.code.len()), (11, PLACE_CODE));
        // A range of one line is that line.
        let one = at(Some(New(10)), New(10)).unwrap();
        assert_eq!((one.start, one.words().as_str()), (None, "lc.txt, line 10"));

        for (start, line, why) in [
            (None, New(30), "line 30 of lc.txt is not in the diff"),
            (None, New(30), "(lines 9 to 12, 48 to 50)"),
            (None, Old(30), "(old lines 9 to 13, 49 to 51)"),
            (Some(New(1)), New(10), "line 1 of lc.txt is not in the diff"),
            (Some(New(11)), New(10), "ends before it starts"),
            // The removed lines come before the added ones.
            (Some(New(10)), Old(11), "ends before it starts"),
        ] {
            let err = at(start, line).unwrap_err();
            assert!(err.contains(why), "{err}");
        }
        let err = place(&d, "nope.txt", None, New(1)).unwrap_err();
        assert_eq!(err, "the PR does not change nope.txt");
        let err = place(&d, "logo.png", None, New(1)).unwrap_err();
        assert!(err.ends_with("binary file"), "{err}");
        // GitHub did not list every file: gic does not know this one.
        let cut = PrDiff {
            files_total: 9,
            ..sandbox_diff()
        };
        let err = place(&cut, "nope.txt", None, New(1)).unwrap_err();
        assert!(err.contains("2 of 9 changed files"), "{err}");
    }

    /// The confirmation of a comment on the diff shows its lines, so the
    /// wrong line is seen before it is sent.
    #[test]
    fn a_comment_on_the_diff_shows_its_lines() {
        let at = |start, line| place(&sandbox_diff(), "lc.txt", start, line).unwrap();
        let mut w = write(WriteKind::LineComment, ctx());
        w.target.place = Some(at(Some(DiffLine::New(9)), DiffLine::New(50)));
        assert_eq!(
            describe(&w),
            [
                "Comment on the diff of o/r#7",
                "head commit 0123456789ab",
                "lc.txt, lines 9 to 50",
                "   line 9",
                "  -line 10",
                "  -line 11",
                "  -line 12",
                "  and 7 more lines",
            ]
        );
        w.target.place = Some(at(None, DiffLine::New(10)));
        w.context.pending = Some(PendingReview {
            id: "PRR_1".into(),
            comments: 2,
            commit_oid: None,
        });
        let lines = describe(&w);
        assert_eq!(lines[2..4], ["lc.txt, line 10", "  +line ten"]);
        assert!(lines[4].contains("stays hidden until"), "{lines:?}");
    }

    /// NEX-38: threads and replies by others after the review; the
    /// viewer's own comments do not count.
    #[test]
    fn activity_since_counts_what_others_wrote_after_the_review() {
        use crate::cache::{CommentRecord, ThreadRecord};
        let c = |who: &str, at: i64| CommentRecord {
            db_id: at as u64,
            author_login: Some(who.into()),
            author_kind: gic_proto::AuthorKind::User,
            body: String::new(),
            created_at_ms: at,
            published_at_ms: None,
            diff_hunk: String::new(),
            author_association: None,
            state: None,
            minimized: None,
            minimized_reason: None,
        };
        let th = |comments: Vec<CommentRecord>| ThreadRecord {
            node_id: "T".into(),
            path: "p".into(),
            line: None,
            original_line: None,
            start_line: None,
            diff_side: None,
            is_resolved: false,
            is_outdated: false,
            comments_total: comments.len() as u64,
            comments,
            viewer_can_resolve: None,
            viewer_can_unresolve: None,
        };
        let threads = vec![
            th(vec![c("lena", 10), c("me", 120), c("jdoe", 130)]),
            th(vec![c("jdoe", 150), c("lena", 160)]),
            th(vec![c("me", 170)]),
            th(vec![c("lena", 20)]),
        ];
        assert_eq!(activity_since(&threads, 100, Some("me")), (1, 1));
        assert_eq!(activity_since(&threads, 100, None), (2, 2));
        // NEX-315: a reply by another in a thread I started since is
        // news to me; before, my thread hid it.
        let mut mine = threads.clone();
        mine[2].comments.push(c("jdoe", 180));
        assert_eq!(activity_since(&mine, 100, Some("me")), (1, 2));
        assert_eq!(activity_since(&mine, 100, None), (2, 2), "one new thread");

        // NEX-161: a thread waits on me when another person wrote last
        // and I took part, or the PR is mine.
        let waits = |t: &ThreadRecord, author: Option<&str>| waits_on_me(t, Some("me"), author);
        assert_eq!(waits(&threads[0], None), Some(true));
        assert_eq!(waits(&threads[1], None), Some(false));
        assert_eq!(waits(&threads[1], Some("me")), Some(true));
        assert_eq!(waits(&threads[2], Some("me")), Some(false));
        // My unsent reply does not answer; a resolved thread waits on no one.
        let mut pending = th(vec![c("me", 10), c("lena", 20), c("me", 30)]);
        pending.comments[2].state = Some("PENDING".into());
        assert_eq!(waits(&pending, None), Some(true));
        pending.is_resolved = true;
        assert_eq!(waits(&pending, None), Some(false));
        // A cut thread or an unknown viewer: not known.
        let mut cut = th(vec![c("me", 10), c("lena", 20)]);
        cut.comments_total = 60;
        assert_eq!(waits(&cut, None), None);
        assert_eq!(waits_on_me(&threads[0], None, None), None);
    }

    /// NEX-318: a review comment is new by when GitHub sent it, not by
    /// when it was drafted. A comment with no sent time (stored before
    /// gic read it, or pending) counts by when it was drafted, as before.
    #[test]
    fn a_comment_is_new_by_when_github_sent_it() {
        use crate::cache::{CommentRecord, ThreadRecord};
        let c = |who: &str, drafted: i64, sent: Option<i64>| CommentRecord {
            db_id: drafted as u64,
            author_login: Some(who.into()),
            author_kind: gic_proto::AuthorKind::User,
            body: String::new(),
            created_at_ms: drafted,
            published_at_ms: sent,
            diff_hunk: String::new(),
            author_association: None,
            state: None,
            minimized: None,
            minimized_reason: None,
        };
        let th = |comments: Vec<CommentRecord>| ThreadRecord {
            node_id: "T".into(),
            path: "p".into(),
            line: None,
            original_line: None,
            start_line: None,
            diff_side: None,
            is_resolved: false,
            is_outdated: false,
            comments_total: comments.len() as u64,
            comments,
            viewer_can_resolve: None,
            viewer_can_unresolve: None,
        };
        // Drafted before 100, sent after it: new.
        let started = th(vec![c("lena", 90, Some(110))]);
        assert!(thread_is_new(&started, 100, Some("me")));
        let replied = th(vec![c("lena", 10, Some(10)), c("jdoe", 95, Some(105))]);
        assert_eq!(new_replies_in(&replied, 100, Some("me")), 1);
        assert_eq!(activity_since(&[started, replied], 100, Some("me")), (1, 1));
        // GitHub can date the sending before the comment was written
        // (Project-Tick/MeshMC#9): the later of the two decides.
        assert!(thread_is_new(
            &th(vec![c("lena", 101, Some(99))]),
            100,
            None
        ));
        assert!(!thread_is_new(
            &th(vec![c("lena", 99, Some(98))]),
            100,
            None
        ));
        // No sent time: the draft time, as before NEX-318.
        assert!(thread_is_new(&th(vec![c("lena", 110, None)]), 100, None));
        assert!(!thread_is_new(&th(vec![c("lena", 90, None)]), 100, None));
    }

    /// NEX-199: GitHub gives one permission for each direction. Live, a
    /// resolved thread said `viewerCanResolve: false` and
    /// `viewerCanUnresolve: true`; an open one the other way round.
    #[test]
    fn a_thread_write_checks_the_permission_of_its_own_direction() {
        let th = |resolved, can_resolve, can_unresolve| crate::cache::ThreadRecord {
            node_id: "PRRT_1".into(),
            path: "p".into(),
            line: Some(1),
            original_line: Some(1),
            start_line: None,
            diff_side: Some("RIGHT".into()),
            is_resolved: resolved,
            is_outdated: false,
            comments: vec![],
            comments_total: 0,
            viewer_can_resolve: can_resolve,
            viewer_can_unresolve: can_unresolve,
        };
        let (resolve, unresolve) = (WriteKind::Resolve, WriteKind::Unresolve);
        let resolved = th(true, Some(false), Some(true));
        let open = th(false, Some(true), Some(false));
        assert_eq!(thread_refusal(unresolve, &resolved), None);
        assert_eq!(thread_refusal(resolve, &open), None);
        assert_eq!(
            thread_refusal(resolve, &resolved).as_deref(),
            Some("the thread is already resolved")
        );
        assert_eq!(
            thread_refusal(unresolve, &open).as_deref(),
            Some("the thread is not resolved")
        );
        // Where GitHub says no, nothing is sent.
        assert_eq!(
            thread_refusal(resolve, &th(false, Some(false), Some(false))).as_deref(),
            Some("GitHub does not let you resolve this thread")
        );
        assert_eq!(
            thread_refusal(unresolve, &th(true, Some(false), Some(false))).as_deref(),
            Some("GitHub does not let you unresolve this thread")
        );
        // Not known (stored before it was asked): GitHub decides.
        assert_eq!(thread_refusal(unresolve, &th(true, None, None)), None);
        assert_eq!(thread_refusal(resolve, &th(false, None, None)), None);
        assert_eq!(thread_refusal(WriteKind::Reply, &resolved), None);
    }

    #[test]
    fn refusals_come_before_any_question() {
        let own = WriteContext {
            viewer_is_author: true,
            ..ctx()
        };
        assert!(refusal(WriteKind::Approve, &own).is_some());
        assert!(refusal(WriteKind::RequestChanges, &own).is_some());
        assert!(refusal(WriteKind::Comment, &own).is_none());
        assert!(refusal(WriteKind::Ready, &ctx()).is_some());
        assert!(refusal(WriteKind::Draft, &ctx()).is_none());
        assert!(refusal(WriteKind::RequestReview, &ctx()).is_some());
        // NEX-167: anyone the repo can assign can be asked.
        let others = WriteContext {
            candidates: vec![Reviewer {
                login: "lena".into(),
                id: "U_1".into(),
            }],
            ..ctx()
        };
        assert!(refusal(WriteKind::RequestReview, &others).is_none());
        let state = |s| WriteContext {
            state: Some(s),
            ..ctx()
        };
        assert!(refusal(WriteKind::Close, &state(PrState::Open)).is_none());
        assert!(refusal(WriteKind::Close, &state(PrState::Closed)).is_some());
        assert!(refusal(WriteKind::Close, &state(PrState::Merged)).is_some());
        assert!(refusal(WriteKind::Reopen, &state(PrState::Closed)).is_none());
        assert!(refusal(WriteKind::Reopen, &state(PrState::Open)).is_some());
        assert!(refusal(WriteKind::Reopen, &state(PrState::Merged)).is_some());
    }

    /// A PR whose merge line says `verdict` with `blockers`, on a repo
    /// that allows squash and rebase and whose viewer last used rebase.
    fn mergeable(verdict: Verdict, blockers: Vec<Blocker>) -> WriteContext {
        WriteContext {
            state: Some(PrState::Open),
            merge: Some(MergeContext {
                base: "trunk".into(),
                auto_merge_allowed: true,
                can_auto_merge: true,
                default_method: Some(MergeMethod::Rebase),
                allowed: vec![MergeMethod::Squash, MergeMethod::Rebase],
                ..MergeContext::default()
            }),
            line: Some(MergeLine {
                head: Some("0123456789abcdef".into()),
                verdict,
                blockers,
                sees_all: true,
                in_stack: Some(false),
            }),
            ..ctx()
        }
    }

    /// NEX-167: a merge goes only when the merge line says ready; the
    /// queue when the base has one, else a merge with the viewer's method.
    /// Required checks that still run take auto-merge, if the repo allows
    /// it. Everything else is refused with the merge line's words.
    /// NEX-192: GitHub refuses the merge mutations for a PR in a native
    /// stack ("must be merged using the asynchronous merge REST API",
    /// seen live). A ready layer is refused before the dialog, and so is
    /// a PR whose stack gic did not read.
    #[test]
    fn a_stacked_pr_is_never_sent_a_merge() {
        let mut stacked = mergeable(Verdict::Ready, vec![]);
        stacked.line.as_mut().unwrap().in_stack = Some(true);
        let why = merge_how(&stacked).unwrap_err();
        assert!(
            why.contains("stack") && why.contains("in the browser"),
            "{why}"
        );
        assert!(refusal(WriteKind::Merge, &stacked).is_some());
        stacked.line.as_mut().unwrap().in_stack = None;
        assert!(merge_how(&stacked).unwrap_err().contains("in a stack"));
        stacked.line.as_mut().unwrap().in_stack = Some(false);
        assert!(merge_how(&stacked).is_ok());
        // A host without stacks (GitHub Enterprise Server, NEX-193): an
        // unread stack does not block, a read one still would.
        stacked.merge.as_mut().unwrap().no_stacks = true;
        stacked.line.as_mut().unwrap().in_stack = None;
        assert!(merge_how(&stacked).is_ok());
        stacked.line.as_mut().unwrap().in_stack = Some(true);
        assert!(merge_how(&stacked).is_err());
    }

    #[test]
    fn a_merge_takes_the_repos_way_and_only_when_ready() {
        let ready = mergeable(Verdict::Ready, vec![]);
        assert_eq!(merge_how(&ready), Ok(MergeHow::Now(MergeMethod::Rebase)));
        let mut queued = ready.clone();
        queued.merge.as_mut().unwrap().queue = true;
        assert_eq!(merge_how(&queued), Ok(MergeHow::Queue));
        // The default method is off: the first one the repo allows.
        let mut other = ready.clone();
        other.merge.as_mut().unwrap().default_method = Some(MergeMethod::Merge);
        assert_eq!(merge_how(&other), Ok(MergeHow::Now(MergeMethod::Squash)));
        other.merge.as_mut().unwrap().allowed.clear();
        assert!(merge_how(&other).is_err());

        let running = mergeable(
            Verdict::Blocked,
            vec![Blocker::RequiredChecksPending(vec!["build".into()])],
        );
        assert_eq!(merge_how(&running), Ok(MergeHow::Auto(MergeMethod::Rebase)));
        // NEX-180: a review or a rule gic cannot see may hold the merge
        // too; then auto-merge would not merge "when the checks pass".
        let mut unseen = running.clone();
        unseen.line.as_mut().unwrap().sees_all = false;
        let why = merge_how(&unseen).unwrap_err();
        assert!(why.contains("cannot see every requirement"), "{why}");
        let mut no_auto = running.clone();
        no_auto.merge.as_mut().unwrap().auto_merge_allowed = false;
        let why = merge_how(&no_auto).unwrap_err();
        assert!(
            why.starts_with("blocked: 1 required check running"),
            "{why}"
        );

        // Anything else that blocks is the merge line's words.
        let review = mergeable(
            Verdict::Blocked,
            vec![
                Blocker::RequiredChecksPending(vec!["build".into()]),
                Blocker::ReviewRequired(Some(1)),
            ],
        );
        let why = merge_how(&review).unwrap_err();
        assert!(why.contains("review required"), "{why}");
        assert_eq!(refusal(WriteKind::Merge, &review), Some(why));
        for v in [Verdict::Unknown, Verdict::NotRead] {
            assert!(merge_how(&mergeable(v, vec![])).is_err());
        }
        assert!(merge_how(&mergeable(Verdict::Blocked, vec![Blocker::Unexplained])).is_err());

        // Not for this head, not read, not open, queued or auto already.
        let mut moved = ready.clone();
        moved.head_oid = "fedcba9876543210".into();
        assert!(merge_how(&moved).unwrap_err().contains("another head"));
        let unread = WriteContext {
            line: None,
            ..ready.clone()
        };
        assert!(merge_how(&unread).is_err());
        let closed = WriteContext {
            state: Some(PrState::Closed),
            ..ready.clone()
        };
        assert!(merge_how(&closed).is_err());
        let mut in_queue = ready.clone();
        in_queue.merge.as_mut().unwrap().in_queue = true;
        assert!(merge_how(&in_queue).is_err());
        let mut auto_on = ready.clone();
        auto_on.merge.as_mut().unwrap().auto_merge_on = true;
        assert!(merge_how(&auto_on).is_err());

        let lines = describe(&write(WriteKind::Merge, ready));
        assert_eq!(lines[0], "Merge o/r#7");
        assert_eq!(lines[2], "into base branch trunk");
        assert!(lines[3].contains("a rebase merge"), "{lines:?}");
        assert!(lines[4].contains("head commit changes"), "{lines:?}");
    }

    #[test]
    fn the_editor_is_chosen_like_gh() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        let none = || None;
        let default = if cfg!(windows) { "notepad" } else { "vi" };
        assert_eq!(editor_command(env(&[]), none).unwrap(), [default]);
        assert_eq!(
            editor_command(env(&[("EDITOR", "nano"), ("VISUAL", "code --wait")]), none).unwrap(),
            ["code", "--wait"]
        );
        assert_eq!(
            editor_command(env(&[("VISUAL", " "), ("EDITOR", "'my editor' -f")]), none).unwrap(),
            ["my editor", "-f"]
        );
        assert!(editor_command(env(&[("EDITOR", "vim \"unclosed")]), none).is_err());
        // NEX-245: gh's order. GH_EDITOR first, and gh is not asked.
        let all: &'static [(&str, &str)] = &[
            ("GH_EDITOR", "hx"),
            ("GIT_EDITOR", "git-ed"),
            ("VISUAL", "visual"),
            ("EDITOR", "editor"),
        ];
        let asked = std::cell::Cell::new(false);
        let gh = || {
            asked.set(true);
            Some("gh-ed --wait".to_owned())
        };
        assert_eq!(editor_command(env(all), gh).unwrap(), ["hx"]);
        assert!(!asked.get(), "gh is asked only without GH_EDITOR");
        // Then gh's setting, before GIT_EDITOR, VISUAL and EDITOR.
        assert_eq!(
            editor_command(env(&all[1..]), || Some("gh-ed --wait".into())).unwrap(),
            ["gh-ed", "--wait"]
        );
        assert_eq!(
            editor_command(env(&all[1..]), || Some(" ".into())).unwrap(),
            ["git-ed"]
        );
        assert_eq!(editor_command(env(&all[2..]), none).unwrap(), ["visual"]);
    }

    /// NEX-245: gh's `editor` setting comes from `gh config get editor`,
    /// which writes nothing. A missing or failing gh is no setting.
    #[cfg(unix)]
    #[test]
    fn gh_editor_reads_gh_config() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("gic-gh-editor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = |name: &str, body: &str| {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let set = script(
            "gh-set",
            "[ \"$*\" = 'config get editor' ] || exit 2\necho 'code --wait'",
        );
        let unset = script("gh-unset", "echo");
        let failing = script("gh-fail", "echo vim; exit 1");
        assert_eq!(gh_editor(set.as_os_str()).as_deref(), Some("code --wait"));
        assert_eq!(gh_editor(unset.as_os_str()), None);
        assert_eq!(gh_editor(failing.as_os_str()), None);
        assert_eq!(gh_editor(dir.join("no-gh").as_os_str()), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The editor gets the draft and its result comes back; the file is
    /// gone afterwards. A failing editor sends nothing.
    #[cfg(unix)]
    #[test]
    fn edit_text_runs_the_editor_on_a_private_file() {
        let cmd = |script: &str| {
            vec![
                "sh".to_owned(),
                "-c".to_owned(),
                script.to_owned(),
                "sh".to_owned(),
            ]
        };
        let record = std::env::temp_dir().join(format!("gic-edit-test-{}", std::process::id()));
        let text = edit_text(
            &cmd(&format!(
                "test \"$(stat -c %a \"$1\" 2>/dev/null || stat -f %Lp \"$1\")\" = 600 \\
                 && printf ' more' >> \"$1\" && echo \"$1\" > '{}'",
                record.display()
            )),
            "draft",
        )
        .unwrap();
        assert_eq!(text, "draft more");
        let used = std::fs::read_to_string(&record).unwrap();
        assert!(
            !std::path::Path::new(used.trim()).exists(),
            "temp file removed"
        );
        let _ = std::fs::remove_file(&record);
        assert!(
            edit_text(&cmd("exit 1"), "x")
                .unwrap_err()
                .contains("nothing was sent")
        );
        assert!(edit_text(&["/no/such/editor".to_owned()], "x").is_err());
    }

    #[test]
    fn bodies_are_checked() {
        assert!(check_body(" \n\t").is_err());
        assert_eq!(check_body("fix this\n\n").unwrap().text, "fix this");
        assert!(check_body(&"x".repeat(MAX_BODY_CHARS + 1)).is_err());
    }

    /// NEX-230: a text the user sends holds nothing a person cannot see.
    /// Text hidden in Unicode Tags, bidi controls, zero-width and other
    /// control characters would reach GitHub as they are, and a model
    /// reads them there. Line breaks, tabs, emoji sequences, scripts that
    /// join letters and the subdivision flags still pass.
    #[test]
    fn bodies_with_hidden_characters_are_refused() {
        let tags: String = "leak"
            .chars()
            .map(|c| char::from_u32(0xE0000 + c as u32).unwrap())
            .collect();
        let refused = [
            format!("Looks good{tags}"),
            "Looks \u{202E}good".into(),
            "Looks\u{200B}good".into(),
            "Looks \u{2066}good\u{2069}".into(),
            "\u{FEFF}Looks good".into(),
            "Looks\u{1b}[2J good".into(),
            "Looks\rgood".into(),
            "Looks good\u{E0101}".into(),
            "a\u{200D}b".into(),
            "👍\u{200D}\u{200D}👍".into(),
        ];
        // Review of #270: every other default-ignorable character and
        // the invisible format controls. "Emoji smuggling" hides 4 bits
        // in each of VS1–16 (`LGTM` and 2,048 of them hold 1 KB); Hangul
        // fillers are blank, so a chain of them with joiners shows
        // nothing.
        let smuggled: String = std::iter::once("LGTM".to_owned())
            .chain((0..2048).map(|i| char::from_u32(0xFE00 + i % 16).unwrap().to_string()))
            .collect();
        let mut more = vec![
            smuggled,
            "ok👍\u{FE0F}\u{FE0F}".into(),
            "\u{FE0F}ok".into(),
            "ok \u{FE0F}".into(),
            "\u{3164}\u{200D}\u{3164}\u{200C}\u{3164}".into(),
            "日\u{200D}\u{3164}".into(),
            "a\u{034F}b".into(),
        ];
        more.extend(
            [
                0x115F, 0x1160, 0x3164, 0xFFA0, 0x17B4, 0x17B5, 0x180B, 0x180D, 0x180F, 0x2065,
                0x206A, 0x206F, 0xFFF0, 0xE0080, 0xE00FF, 0xE01F0, 0xE0FFF, 0x1BCA0, 0x1BCA3,
                0x1D173, 0x1D17A, 0x13430, 0x1343F,
            ]
            .map(|c| format!("ok{}ok", char::from_u32(c).unwrap())),
        );
        for text in refused.iter().chain(&more) {
            let short: String = text.chars().take(12).collect();
            let Err(why) = check_body(text) else {
                panic!("passed: {short:?}…")
            };
            assert!(why.contains("U+"), "{short:?}: {why}");
            assert!(!why.contains(text.as_str()), "the text is not echoed");
        }
        assert!(
            check_body(&format!("ok{tags}"))
                .unwrap_err()
                .contains("U+E006C")
        );
        // NEX-242 (founder, 2026-10-25): a space that is not U+0020 (a
        // French narrow no-break space, a pasted no-break space) becomes
        // U+0020, counted; other hidden characters are still refused.
        assert_eq!(
            check_body("Merci\u{202F}! A\u{00A0}B\u{3000}C\u{2028}"),
            Ok(Body {
                text: "Merci ! A B C".into(),
                spaces_replaced: 3,
            }),
            "a trailing separator is trimmed, not counted"
        );
        assert!(
            check_body("Merci\u{202F}!\u{200B}")
                .unwrap_err()
                .contains("U+200B, character 8")
        );
        for text in [
            "Fix this.\n\n\tIndented.",
            "Windows lines\r\nwork",
            "Nice 👩\u{200D}💻 and ❤\u{FE0F}\u{200D}🔥 and 🏳\u{FE0F}\u{200D}🌈",
            "👍🏽 skin tones",
            "می\u{200C}خواهم",
            "Go 🏴\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}!",
            "plain café, 日本語",
            "keycap 1\u{FE0F}\u{20E3}, text ☺\u{FE0E}, emoji ☺\u{FE0F}",
        ] {
            assert_eq!(
                check_body(text),
                Ok(Body {
                    text: text.into(),
                    spaces_replaced: 0
                }),
                "{text:?}"
            );
        }
    }

    #[test]
    fn the_confirmation_names_the_commit_and_the_pending_review() {
        let pending = WriteContext {
            pending: Some(PendingReview {
                id: "PRR_1".into(),
                comments: 2,
                commit_oid: Some("fedcba9876543210".into()),
            }),
            ..ctx()
        };
        let lines = describe(&write(WriteKind::Approve, pending.clone()));
        assert_eq!(lines[0], "Approve o/r#7");
        assert_eq!(lines[1], "on commit fedcba987654 (your pending review's)");
        assert!(lines[2].contains("pending review from GitHub (2 comments)"));
        let reply = describe(&write(WriteKind::Reply, pending));
        assert!(reply.last().unwrap().contains("stays hidden"));
        let plain = describe(&write(WriteKind::Comment, ctx()));
        assert_eq!(plain[1], "head commit 0123456789ab");
        assert_eq!(plain.len(), 2);
        // NEX-60 (P6): the PR moved since the user looked.
        let mut moved = write(WriteKind::Approve, ctx());
        moved.target.seen_head = Some("aaaaaaaaaaaaaaaa".into());
        let lines = describe(&moved);
        assert_eq!(
            lines[2],
            "The PR has new commits since you looked (aaaaaaaaaaaa..0123456789ab)."
        );
        moved.target.seen_head = Some("0123456789abcdef".into());
        assert_eq!(describe(&moved).len(), 2, "not moved: no warning");
    }

    /// `R`'s proposal (#676): only askable people; never the viewer nor
    /// the PR's author, who are not counted as left out either; the
    /// others are counted. Proposed candidates come first, in the
    /// history's order; the rest keep the host's order.
    #[test]
    fn propose_keeps_askable_people_in_the_historys_order() {
        let person = |login: &str| Reviewer {
            login: login.into(),
            id: format!("U_{login}"),
        };
        let mut c = WriteContext {
            reviewers: vec![person("pat")],
            candidates: vec![person("amy"), person("Ben"), person("cal"), person("dan")],
            ..ctx()
        };
        let p = |login: &str, files: u64| PathReviewer {
            login: login.into(),
            files,
            last_at_ms: Some(5),
        };
        let history = PathHistory::Read {
            from_ms: 1,
            files: 4,
            files_total: 9,
            author: Some("Auth".into()),
            people: vec![
                p("me", 4),
                p("auth", 4),
                p("cal", 3),
                p("gone", 3),
                p("pat", 2),
                p("ben", 1),
            ],
        };
        propose(&mut c, Ok(history), "ME");
        let logins: Vec<&str> = c.askable().map(|r| r.login.as_str()).collect();
        assert_eq!(logins, ["pat", "cal", "Ben", "amy", "dan"]);
        assert_eq!(
            c.path_reviewers,
            Some(PathReviewers::Known {
                from_ms: 1,
                files: 4,
                files_total: 9,
                people: vec![p("cal", 3), p("pat", 2), p("ben", 1)],
                left_out: 1,
            })
        );
        assert_eq!(c.path_files(&person("pat")), Some(2));
        assert_eq!(c.path_files(&person("amy")), None);

        // Not known stays not known.
        let mut c = ctx();
        propose(&mut c, Ok(PathHistory::NoHistory), "me");
        assert_eq!(c.path_reviewers, Some(PathReviewers::NoHistory));
        propose(&mut c, Err(crate::Error::Internal("x".into())), "me");
        assert!(matches!(
            c.path_reviewers,
            Some(PathReviewers::Unreadable(_))
        ));
    }

    /// Most files first, then the latest review, then the login: never
    /// by how fast someone reviewed.
    #[test]
    fn path_order_is_files_then_latest_then_login() {
        let p = |login: &str, files: u64, at: Option<i64>| PathReviewer {
            login: login.into(),
            files,
            last_at_ms: at,
        };
        let mut v = vec![
            p("zed", 1, Some(9)),
            p("amy", 1, None),
            p("Bo", 1, Some(9)),
            p("cat", 2, Some(1)),
        ];
        path_order(&mut v);
        let logins: Vec<&str> = v.iter().map(|p| p.login.as_str()).collect();
        assert_eq!(logins, ["cat", "Bo", "zed", "amy"]);
    }
}
