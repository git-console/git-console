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

use ngt_proto::{PrId, PrRef};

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
}

/// The viewer's review that is pending on the host (started on the web,
/// not submitted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingReview {
    pub id: String,
    /// Comments in it, as the host reported.
    pub comments: u64,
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
    let mut lines = vec![format!("{} {}", capitalize(w.kind.verb()), w.target.pr_ref)];
    let head: String = w.context.head_oid.chars().take(12).collect();
    lines.push(format!("head commit {head}"));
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
            },
            kind,
            context: ctx,
            body: None,
            reviewer: None,
        }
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
            }),
            ..ctx()
        };
        let lines = describe(&write(WriteKind::Approve, pending.clone()));
        assert_eq!(lines[0], "Approve o/r#7");
        assert_eq!(lines[1], "head commit 0123456789ab");
        assert!(lines[2].contains("pending review from GitHub (2 comments)"));
        let reply = describe(&write(WriteKind::Reply, pending));
        assert!(reply.last().unwrap().contains("stays hidden"));
        assert_eq!(describe(&write(WriteKind::Comment, ctx())).len(), 2);
    }
}
