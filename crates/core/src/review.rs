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

use ngt_proto::{PrId, PrRef, ReviewDecision};

/// What reviewers with write access said last (NEX-151): GitHub's
/// `latestOpinionatedReviews`, counted. Each reviewer counts once, with
/// their last approval or change request; a later comment does not
/// replace it (`latestReviews` does).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opinions {
    pub approved: u64,
    pub changes_requested: u64,
}

/// The review state to show (NEX-151). GitHub's `reviewDecision` is
/// `null` when the base asks for no approval, also after approvals; it was
/// also `null` on a PR that a ruleset blocked
/// (hashgraph-online/hol-guard#3537). So `null` alone never means "no
/// review required".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewNow {
    /// Not read, or an answer ngt cannot read.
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

/// Threads started and replies written by others after `since_ms`, from
/// the stored threads: (new threads, new replies in older threads). The
/// viewer's own comments (`me`) do not count. A thread cut by the host
/// counts only the comments it holds.
pub fn activity_since(
    threads: &[crate::cache::ThreadRecord],
    since_ms: i64,
    me: Option<&str>,
) -> (usize, usize) {
    let by_other =
        |c: &crate::cache::CommentRecord| me.is_none() || c.author_login.as_deref() != me;
    let mut new_threads = 0;
    let mut new_replies = 0;
    for th in threads {
        let mut comments = th.comments.iter();
        match comments.next() {
            Some(first) if first.created_at_ms > since_ms => {
                if by_other(first) {
                    new_threads += 1;
                }
            }
            Some(_) => {
                new_replies += comments
                    .filter(|c| c.created_at_ms > since_ms && by_other(c))
                    .count();
            }
            None => {}
        }
    }
    (new_threads, new_replies)
}

/// Whether an open thread waits on the viewer's reply (NEX-161): another
/// person wrote its last sent comment, and the viewer wrote in it before
/// or opened the PR (`author`). A pending comment (the viewer's unsent
/// review) is not sent. `None` when ngt cannot tell: the viewer is not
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
    Reply,
    Resolve,
    Unresolve,
    /// Draft to ready for review.
    Ready,
    /// Ready to draft.
    Draft,
    /// Ask a reviewer who reviewed before to review again.
    RequestReview,
}

impl WriteKind {
    /// Whether the write needs a text the user writes.
    pub fn needs_body(self) -> bool {
        matches!(self, Self::RequestChanges | Self::Comment | Self::Reply)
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
            Self::Reply => "reply to a thread on",
            Self::Resolve => "resolve a thread on",
            Self::Unresolve => "unresolve a thread on",
            Self::Ready => "mark ready for review",
            Self::Draft => "convert to draft",
            Self::RequestReview => "re-request a review on",
        }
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
    /// The head commit the user saw when choosing the write (NEX-60): the
    /// confirmation says if the PR moved since.
    pub seen_head: Option<String>,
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteContext {
    /// The PR's head commit: a review is sent for exactly this commit.
    pub head_oid: String,
    pub viewer_is_author: bool,
    pub is_draft: bool,
    pub pending: Option<PendingReview>,
    /// Users with a submitted review, except the viewer and the author.
    pub reviewers: Vec<Reviewer>,
}

/// One write, ready to send after the user confirms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Write {
    pub target: WriteTarget,
    pub kind: WriteKind,
    pub context: WriteContext,
    pub body: Option<String>,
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
        WriteKind::RequestReview if ctx.reviewers.is_empty() => {
            Some("nobody else has reviewed this PR yet".into())
        }
        _ => None,
    }
}

/// A body the host will take: not blank, not too long. Returns the text
/// to send.
pub fn check_body(text: &str) -> Result<String, String> {
    let text = text.trim_end();
    if text.trim().is_empty() {
        return Err("the text is empty; nothing was sent".into());
    }
    let n = text.chars().count();
    if n > MAX_BODY_CHARS {
        return Err(format!(
            "the text has {n} characters; GitHub takes at most {MAX_BODY_CHARS}"
        ));
    }
    Ok(text.to_owned())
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
            "The PR has new commits since you looked ({} → {}).",
            short(seen),
            short(&w.context.head_oid)
        ));
    }
    if let Some(r) = &w.reviewer {
        lines.push(format!("reviewer {}", r.login));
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
        _ => {}
    }
    lines
}

/// The editor for bodies, as git picks it: `$VISUAL`, then `$EDITOR`, then
/// `vi`. The value is split like a shell would (`code --wait`); it is not
/// run through a shell. `env` reads one variable.
pub fn editor_command(env: impl Fn(&str) -> Option<String>) -> Result<Vec<String>, String> {
    let raw = ["VISUAL", "EDITOR"]
        .into_iter()
        .filter_map(&env)
        .find(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "vi".into());
    match shlex::split(&raw) {
        Some(words) if !words.is_empty() => Ok(words),
        _ => Err(format!("cannot read the editor command `{raw}`")),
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
    let path = std::env::temp_dir().join(format!("ngt-{}-{nanos}.md", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let cannot = |what: &str, e: std::io::Error| format!("cannot {what} {}: {e}", path.display());
    opts.open(&path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, initial.as_bytes()))
        .map_err(|e| cannot("write", e))?;
    let status = std::process::Command::new(program)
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
    use ngt_proto::Host;

    fn ctx() -> WriteContext {
        WriteContext {
            head_oid: "0123456789abcdef".into(),
            viewer_is_author: false,
            is_draft: false,
            pending: None,
            reviewers: vec![],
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
                seen_head: None,
            },
            kind,
            context: ctx,
            body: None,
            reviewer: None,
        }
    }

    /// NEX-38: threads and replies by others after the review; the
    /// viewer's own comments do not count.
    #[test]
    fn activity_since_counts_what_others_wrote_after_the_review() {
        use crate::cache::{CommentRecord, ThreadRecord};
        let c = |who: &str, at: i64| CommentRecord {
            db_id: at as u64,
            author_login: Some(who.into()),
            author_is_bot: false,
            body: String::new(),
            created_at_ms: at,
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
        };
        let threads = vec![
            th(vec![c("lena", 10), c("me", 120), c("jdoe", 130)]),
            th(vec![c("jdoe", 150), c("lena", 160)]),
            th(vec![c("me", 170)]),
            th(vec![c("lena", 20)]),
        ];
        assert_eq!(activity_since(&threads, 100, Some("me")), (1, 1));
        assert_eq!(activity_since(&threads, 100, None), (2, 2));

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
    }

    #[test]
    fn the_editor_is_chosen_like_git() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        assert_eq!(editor_command(env(&[])).unwrap(), ["vi"]);
        assert_eq!(
            editor_command(env(&[("EDITOR", "nano"), ("VISUAL", "code --wait")])).unwrap(),
            ["code", "--wait"]
        );
        assert_eq!(
            editor_command(env(&[("VISUAL", " "), ("EDITOR", "'my editor' -f")])).unwrap(),
            ["my editor", "-f"]
        );
        assert!(editor_command(env(&[("EDITOR", "vim \"unclosed")])).is_err());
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
        let record = std::env::temp_dir().join(format!("ngt-edit-test-{}", std::process::id()));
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
        assert_eq!(check_body("fix this\n\n").unwrap(), "fix this");
        assert!(check_body(&"x".repeat(MAX_BODY_CHARS + 1)).is_err());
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
            "The PR has new commits since you looked (aaaaaaaaaaaa → 0123456789ab)."
        );
        moved.target.seen_head = Some("0123456789abcdef".into());
        assert_eq!(describe(&moved).len(), 2, "not moved: no warning");
    }
}
