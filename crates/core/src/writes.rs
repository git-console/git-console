//! Review writes from the command line (NEX-45): `gic pr approve`,
//! `comment`, `reply`, `resolve` and the others. The three steps of ADR
//! 0019 (prepare, confirm, send once), with the confirmation bound to the
//! dry run through its plan ID (`plan.rs`).

use crate::cache::Cache;
use crate::grammar::PrTarget;
use crate::provider::Provider;
use crate::review::{self, Write, WriteContext, WriteKind, WriteTarget};
use crate::sent_plans::{self, Before, Known, SentPlans};
use crate::web::DiffLine;
use crate::{Error, Result};
use gic_proto::{AccountId, PrRef};

/// What the command asks for, before the host is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub kind: WriteKind,
    /// The thread's node ID (`PRRT_…`), for thread writes.
    pub thread: Option<String>,
    /// The reviewer to ask again, for `request-review`.
    pub login: Option<String>,
    /// The text, as given (checked here).
    pub body: Option<String>,
    /// The lines to comment on, for a comment on the diff.
    pub place: Option<Lines>,
}

/// Lines of the PR's diff, as the command names them: looked up in the
/// diff of the head before anything is planned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lines {
    pub path: String,
    pub start: Option<DiffLine>,
    pub line: DiffLine,
}

/// Longest text file read for a body: GitHub's limit in 4-byte characters.
const MAX_BODY_BYTES: u64 = 4 * review::MAX_BODY_CHARS as u64;

/// The text of `--body` or `--body-file` (`-` reads stdin). Blocking:
/// call it outside async code. A file longer than any body GitHub takes
/// is refused before it is read to the end.
pub fn read_body(text: &crate::grammar::BodyArgs) -> Result<Option<String>> {
    use std::io::Read;
    let Some(path) = &text.body_file else {
        return Ok(text.body.clone());
    };
    let io = |source: std::io::Error| Error::Io {
        context: format!("reading the text from {}", path.display()),
        source,
    };
    let mut bytes = Vec::new();
    let reader: Box<dyn Read> = if path.as_os_str() == "-" {
        Box::new(std::io::stdin())
    } else {
        Box::new(std::fs::File::open(path).map_err(io)?)
    };
    reader
        .take(MAX_BODY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > MAX_BODY_BYTES {
        return Err(Error::Usage(format!(
            "the text is longer than GitHub takes ({} characters); nothing was sent",
            review::MAX_BODY_CHARS
        )));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| Error::Usage("the text is not UTF-8; nothing was sent".into()))
}

/// What the write did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The host said it was done.
    Sent,
    /// The answer was lost; the write may or may not have happened.
    Unknown(String),
}

/// A write, planned and maybe sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub pr_ref: PrRef,
    /// The PR's stable ID (NEX-230).
    pub pr_id: gic_proto::PrId,
    /// The PR's head when the write was planned.
    pub head: String,
    pub kind: WriteKind,
    pub thread: Option<String>,
    /// The lines a comment on the diff is on.
    pub place: Option<review::Place>,
    pub reviewer: Option<String>,
    pub body: Option<String>,
    /// Odd spaces made plain spaces in `body` (NEX-242).
    pub spaces_replaced: usize,
    /// How a merge goes (NEX-167).
    pub merge: Option<review::MergeHow>,
    /// The confirmation's lines (`review::describe`).
    pub lines: Vec<String>,
    pub plan_id: String,
    /// The last time a command sent this same write (#1021).
    pub sent_before: Option<Before>,
    /// `None`: a dry run, nothing was sent.
    pub outcome: Option<Outcome>,
}

impl Report {
    /// 6 for a dry run, 0 when sent, 1 when the answer was lost.
    pub fn exit_status(&self) -> u8 {
        match &self.outcome {
            None => crate::ErrorCode::RefusedWrite.exit_status(),
            Some(Outcome::Sent) => 0,
            Some(Outcome::Unknown(_)) => 1,
        }
    }
}

/// The command name of a write kind, as the grammar spells it.
pub fn command(kind: WriteKind) -> &'static str {
    match kind {
        WriteKind::Approve => "pr approve",
        WriteKind::RequestChanges => "pr request-changes",
        WriteKind::Comment | WriteKind::LineComment => "pr comment",
        WriteKind::Reply => "pr reply",
        WriteKind::Resolve => "pr resolve",
        WriteKind::Unresolve => "pr unresolve",
        WriteKind::Ready => "pr ready",
        WriteKind::Draft => "pr draft",
        WriteKind::RequestReview => "pr request-review",
        WriteKind::Merge => "pr merge",
        WriteKind::Close => "pr close",
        WriteKind::Reopen => "pr reopen",
    }
}

/// The plan ID of a write: the account, the PR, its head, and everything
/// the write sends. A pending review is part of it: approving submits
/// that review.
/// A merge also names how it goes (NEX-167): the queue, auto-merge or a
/// merge now, the method and the base branch; the head is its
/// `expectedHeadOid`.
pub fn plan_id(account: &AccountId, w: &Write) -> String {
    let pr = w.target.pr.to_string();
    let pending = w
        .context
        .pending
        .as_ref()
        .map_or("no pending review".to_owned(), |p| {
            format!("pending {} {}", p.id, p.comments)
        });
    let opt = |label: &str, v: Option<&str>| match v {
        Some(v) => format!("{label} {v}"),
        None => format!("no {label}"),
    };
    let parts = [
        crate::plan::account(account),
        command(w.kind).to_owned(),
        pr,
        w.context.head_oid.clone(),
        opt("thread", w.target.thread.as_deref()),
        opt("reviewer", w.reviewer.as_ref().map(|r| r.id.as_str())),
        pending,
        opt("body", w.body.as_deref()),
    ];
    let mut parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    // Only a merge adds a part: other writes keep their plan IDs.
    let how = (w.kind == WriteKind::Merge).then(|| match review::merge_how(&w.context) {
        Ok(how) => format!(
            "merge {} {} expected head {} into {}",
            how.code(),
            how.method().map_or("queue's method", |m| m.as_str()),
            w.context.head_oid,
            w.context.merge.as_ref().map_or("", |m| &m.base)
        ),
        Err(why) => format!("merge refused: {why}"),
    });
    if let Some(how) = &how {
        parts.push(how);
    }
    // Only a comment on the diff has a place.
    let place = w.target.place.as_ref().map(review::Place::key);
    if let Some(place) = &place {
        parts.push("on the diff");
        parts.push(place);
    }
    crate::plan::id(&w.context.head_oid, &parts)
}

/// The names gic remembers a sent write by. A comment or a review with a
/// text is known by that text too: with a pending review, sending it
/// changes the plan.
fn key(account: &AccountId, w: &Write) -> sent_plans::Key {
    // The same text on another line is another comment.
    let place = w
        .target
        .place
        .as_ref()
        .map_or(String::new(), review::Place::key);
    let text = w.body.as_deref().map(|body| {
        sent_plans::text_key(&[
            &crate::plan::account(account),
            command(w.kind),
            &w.target.pr.to_string(),
            w.target.thread.as_deref().unwrap_or(&place),
            body,
        ])
    });
    sent_plans::Key {
        plan: plan_id(account, w),
        text,
    }
}

/// The write the request names, or why it cannot go ahead. Nothing is
/// sent. A refusal is a usage error: the command asks for something the
/// PR does not allow now.
pub fn build(target: WriteTarget, req: &Request, context: WriteContext) -> Result<Write> {
    let refused = |why: String| Error::WriteRefused(format!("{why}; nothing was sent"));
    if let Some(why) = review::refusal(req.kind, &context) {
        return Err(refused(why));
    }
    let body = match (&req.body, req.kind) {
        (
            Some(text),
            WriteKind::Approve
            | WriteKind::RequestChanges
            | WriteKind::Comment
            | WriteKind::LineComment
            | WriteKind::Reply,
        ) => Some(review::check_body(text).map_err(refused)?),
        (None, kind) if kind.needs_body() => {
            return Err(Error::Usage(format!(
                "`{}` needs a text: --body TEXT or --body-file PATH (- reads stdin)",
                command(kind)
            )));
        }
        (Some(_), kind) => {
            return Err(Error::Usage(format!("`{}` takes no text", command(kind))));
        }
        (None, _) => None,
    };
    let reviewer = match (req.kind, &req.login) {
        (WriteKind::RequestReview, Some(login)) => Some(
            context
                .askable()
                .find(|r| r.login.eq_ignore_ascii_case(login))
                .cloned()
                .ok_or_else(|| {
                    refused(format!(
                        "{} cannot be asked for a review here: GitHub does not list them \
                         among the people this repo can assign, nor among the PR's past \
                         reviewers (GitHub answers such a request with no error and asks \
                         nobody)",
                        crate::text::clean(login),
                    ))
                })?,
        ),
        (WriteKind::RequestReview, None) => {
            return Err(Error::Usage(
                "`pr request-review` needs the LOGIN of the person to ask".into(),
            ));
        }
        _ => None,
    };
    Ok(Write {
        target,
        kind: req.kind,
        context,
        spaces_replaced: body.as_ref().map_or(0, |b| b.spaces_replaced),
        body: body.map(|b| b.text),
        reviewer,
    })
}

/// Read the PR and what the write depends on, plan the write, and with
/// `confirm` send it once, if the plan is still the dry run's. The PR is
/// read again after a send, whatever happened, so the cache shows it.
/// `sent` holds the plans sent before: none goes out twice (#1021).
pub async fn run<P: Provider>(
    provider: &P,
    cache: &Cache,
    sent: &SentPlans,
    target: &PrTarget,
    req: &Request,
    confirm: Option<&str>,
    clock: crate::session::Clock,
) -> Result<Report> {
    crate::agent::fetch_pr(provider, cache, target, clock).await?;
    let pr = crate::agent::pr_for_status(cache, target).await?;
    // Where the thread is, for the dry run's lines (NEX-203).
    let mut place = None;
    if let Some(thread) = &req.thread {
        let detail = pr.detail.as_ref();
        let found = detail.and_then(|d| d.threads.iter().find(|t| t.node_id == *thread));
        match (req.kind, found) {
            (_, None) => {
                let (listed, total) = detail.map_or((0, 0), |d| (d.threads.len(), d.threads_total));
                let partial = if (listed as u64) < total {
                    format!(" (gic read {listed} of its {total} threads)")
                } else {
                    String::new()
                };
                return Err(Error::NotFound {
                    what: format!(
                        "review thread `{}` on {}{partial}",
                        crate::text::clean(thread),
                        pr.summary.pr_ref
                    ),
                });
            }
            (kind, Some(t)) => {
                if let Some(why) = review::thread_refusal(kind, t) {
                    return Err(Error::WriteRefused(format!("{why}; nothing was sent")));
                }
                place = Some(t.place());
            }
        }
    }
    let (mut context, diff) = match &req.place {
        None => (
            provider
                .write_context(&pr.node_id, req.login.as_deref())
                .await?,
            None,
        ),
        Some(_) => {
            let (context, diff) = tokio::join!(
                provider.write_context(&pr.node_id, None),
                diff_of(provider, cache, &pr, clock)
            );
            (context?, Some(diff?))
        }
    };
    // The lines, in the diff of the head the comment goes to.
    let lines = match (&req.place, diff) {
        (Some(at), Some(diff)) => {
            if diff.head_oid != context.head_oid {
                return Err(Error::WriteRefused(
                    "the PR moved while gic read its diff: try again; nothing was sent".into(),
                ));
            }
            Some(
                review::place(&diff, &at.path, at.start, at.line)
                    .map_err(|why| Error::WriteRefused(format!("{why}; nothing was sent")))?,
            )
        }
        _ => None,
    };
    // The merge line of the PR just read (NEX-167): a merge goes only
    // when it says ready.
    if req.kind == WriteKind::Merge {
        context.line = Some(review::MergeLine::of(&pr));
    }
    let write = build(
        WriteTarget {
            pr: pr.summary.id.clone(),
            pr_ref: pr.summary.pr_ref.clone(),
            node_id: pr.node_id.clone(),
            thread: req.thread.clone(),
            place: lines,
            seen_head: None,
        },
        req,
        context,
    )?;
    let key = key(cache.account(), &write);
    let earlier = sent.before(&key).await?;
    let before = earlier.send();
    let plan_id = sent_plans::id(&key.plan, earlier.plan.as_ref());
    let outcome = match confirm {
        None => None,
        Some(given) => {
            let ticket = sent
                .begin(given, &key, earlier.plan, crate::plan::check, clock())
                .await?;
            let answer = provider.write(&write).await;
            let known = match &answer {
                Ok(()) => Some(Known::Sent),
                Err(e) => e.may_have_applied().then_some(Known::Unknown),
            };
            sent.end(ticket, known).await;
            tracing::info!(
                kind = command(write.kind),
                ok = answer.is_ok(),
                "review write sent for a command"
            );
            // Show the PR as it is now; a failed read keeps the old rows.
            if let Err(e) = crate::agent::fetch_pr(provider, cache, target, clock).await {
                tracing::warn!(error = %e.log_text(), "reading the PR after a write failed");
            }
            Some(match answer {
                Ok(()) => Outcome::Sent,
                Err(e) if e.may_have_applied() => Outcome::Unknown(format!(
                    "the answer was lost ({e}); the write may have happened: read the PR \
                     before you try again"
                )),
                Err(e) => return Err(e),
            })
        }
    };
    Ok(Report {
        pr_ref: write.target.pr_ref.clone(),
        pr_id: write.target.pr.clone(),
        head: write.context.head_oid.clone(),
        kind: write.kind,
        thread: write.target.thread.clone(),
        place: write.target.place.clone(),
        reviewer: write.reviewer.as_ref().map(|r| r.login.clone()),
        body: write.body.clone(),
        spaces_replaced: write.spaces_replaced,
        merge: (write.kind == WriteKind::Merge)
            .then(|| review::merge_how(&write.context).ok())
            .flatten(),
        lines: {
            let mut lines = review::describe(&write);
            // As the TUI's dialog says it, after the action line.
            if let Some(place) = place {
                lines.insert(1, format!("thread at {place}"));
            }
            if let (Some(before), None) = (&before, &outcome) {
                lines.push(before.line(clock()));
            }
            lines
        },
        plan_id,
        sent_before: before,
        outcome,
    })
}

/// The PR's diff at its head: the stored one when it is, else GitHub's.
async fn diff_of<P: Provider>(
    provider: &P,
    cache: &Cache,
    pr: &crate::cache::PrView,
    clock: crate::session::Clock,
) -> Result<crate::diff::PrDiff> {
    let id = pr.summary.id.clone();
    if let Some(stored) = cache.get_pr_diff(id.clone()).await?
        && crate::session::diff_current(pr.summary.details.as_ref(), &stored)
    {
        return Ok(stored);
    }
    let started = clock();
    let diff = provider
        .pr_diff(&pr.summary.pr_ref.full_name, id.number, started)
        .await?;
    cache.record_pr_diff(id, started, diff.clone()).await?;
    Ok(diff)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::{PendingReview, Reviewer};
    use gic_proto::{Host, PrId};

    fn target(thread: Option<&str>) -> WriteTarget {
        WriteTarget {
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
            node_id: "PR_7".into(),
            thread: thread.map(str::to_owned),
            place: None,
            seen_head: None,
        }
    }

    fn context() -> WriteContext {
        WriteContext {
            head_oid: "a".repeat(40),
            viewer_is_author: false,
            is_draft: false,
            pending: None,
            reviewers: vec![Reviewer {
                login: "Mona".into(),
                id: "U_1".into(),
            }],
            ..WriteContext::default()
        }
    }

    fn account(host: &str, user_db_id: u64) -> AccountId {
        AccountId {
            host: gic_proto::Host::parse(host).unwrap(),
            user_db_id,
        }
    }

    fn plan_of(w: &Write) -> String {
        plan_id(&account("github.com", 7), w)
    }

    /// #1021: with a pending review, a reply changes its own plan. gic
    /// still knows it by its text.
    #[test]
    fn a_text_is_known_after_the_pending_review_grew() {
        let me = account("github.com", 7);
        let with = |comments| WriteContext {
            pending: Some(PendingReview {
                id: "PRR_1".into(),
                comments,
                commit_oid: None,
            }),
            ..context()
        };
        let key_of = |body, comments| {
            let w = build(target(None), &req(WriteKind::Comment, body), with(comments));
            key(&me, &w.unwrap())
        };
        let (first, again) = (key_of(Some("hi"), 1), key_of(Some("hi"), 2));
        assert_ne!(first.plan, again.plan);
        assert!(first.text.is_some() && first.text == again.text);
        assert_ne!(first.text, key_of(Some("ho"), 1).text);
    }

    /// #645: a dry run as one account is no plan of another: another user
    /// on the host, or the same ID on another host.
    #[test]
    fn the_plan_id_names_the_account() {
        let w = build(target(None), &req(WriteKind::Approve, None), context()).unwrap();
        let mine = plan_of(&w);
        for other in [account("github.com", 8), account("ghe.corp", 7)] {
            let theirs = plan_id(&other, &w);
            let err = crate::plan::check(&mine, &theirs).unwrap_err();
            assert_eq!(err.code(), crate::ErrorCode::PlanStale);
            assert!(err.to_string().contains("another account"), "{err}");
        }
    }

    fn req(kind: WriteKind, body: Option<&str>) -> Request {
        Request {
            place: None,
            kind,
            thread: None,
            login: None,
            body: body.map(str::to_owned),
        }
    }

    /// NEX-45: the plan ID names the head and everything the write sends:
    /// the text, the thread, the reviewer, a pending review it submits.
    #[test]
    fn the_plan_id_changes_with_what_the_write_sends() {
        let approve = |body: Option<&str>, ctx: WriteContext| {
            plan_of(&build(target(None), &req(WriteKind::Approve, body), ctx).unwrap())
        };
        let base = approve(None, context());
        assert!(base.starts_with("p1.aaaaaaaaaaaa."), "{base}");
        assert_eq!(base, approve(None, context()));
        assert_ne!(base, approve(Some("LGTM"), context()));
        let moved = WriteContext {
            head_oid: "b".repeat(40),
            ..context()
        };
        assert_ne!(base, approve(None, moved));
        let pending = WriteContext {
            pending: Some(PendingReview {
                id: "PRR_1".into(),
                comments: 2,
                commit_oid: None,
            }),
            ..context()
        };
        assert_ne!(base, approve(None, pending));
        let comment = plan_of(
            &build(
                target(None),
                &req(WriteKind::Comment, Some("LGTM")),
                context(),
            )
            .unwrap(),
        );
        assert_ne!(approve(Some("LGTM"), context()), comment);
        let resolve = |thread| {
            plan_of(
                &build(
                    target(Some(thread)),
                    &req(WriteKind::Resolve, None),
                    context(),
                )
                .unwrap(),
            )
        };
        assert_ne!(resolve("PRRT_1"), resolve("PRRT_2"));
        // A body that only differs in trailing space is the same text.
        assert_eq!(
            approve(Some("LGTM"), context()),
            approve(Some("LGTM \n"), context())
        );
    }

    /// NEX-242 (founder, 2026-10-25): odd spaces in a body become plain
    /// spaces; the dry run says how many, and its plan is of the text it
    /// sends, so `--confirm` with the same body sends exactly that.
    #[test]
    fn odd_spaces_become_plain_spaces_and_the_plan_says_so() {
        let w = build(
            target(None),
            &req(WriteKind::Comment, Some("Merci\u{202F}! A\u{00A0}B")),
            context(),
        )
        .unwrap();
        assert_eq!(w.body.as_deref(), Some("Merci ! A B"));
        assert_eq!(w.spaces_replaced, 2);
        assert_eq!(
            review::describe(&w).last().map(String::as_str),
            Some("2 odd spaces became plain spaces")
        );
        let plain = build(
            target(None),
            &req(WriteKind::Comment, Some("Merci ! A B")),
            context(),
        )
        .unwrap();
        assert_eq!(plan_of(&w), plan_of(&plain));
        assert_eq!(plain.spaces_replaced, 0);
        assert!(
            !review::describe(&plain)
                .iter()
                .any(|l| l.contains("odd space"))
        );
        let one = build(
            target(None),
            &req(WriteKind::Comment, Some("a\u{3000}b")),
            context(),
        )
        .unwrap();
        assert_eq!(
            review::describe(&one).last().map(String::as_str),
            Some("1 odd space became a plain space")
        );
    }

    #[test]
    fn a_write_the_pr_does_not_allow_is_refused_before_it_is_planned() {
        let own = WriteContext {
            viewer_is_author: true,
            ..context()
        };
        let err = build(target(None), &req(WriteKind::Approve, None), own).unwrap_err();
        assert_eq!(err.code(), crate::ErrorCode::Usage);
        assert!(err.to_string().contains("your own pull request"), "{err}");
        let err = build(target(None), &req(WriteKind::Comment, None), context()).unwrap_err();
        assert!(err.to_string().contains("--body"), "{err}");
        let err = build(
            target(None),
            &req(WriteKind::Comment, Some("  \n")),
            context(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("empty"), "{err}");
        let err = build(target(None), &req(WriteKind::Draft, Some("x")), context()).unwrap_err();
        assert!(err.to_string().contains("takes no text"), "{err}");
        let mut again = req(WriteKind::RequestReview, None);
        again.login = Some("octocat".into());
        let err = build(target(None), &again, context()).unwrap_err();
        assert!(err.to_string().contains("cannot be asked"), "{err}");
        again.login = Some("mona".into());
        let w = build(target(None), &again, context()).unwrap();
        assert_eq!(w.reviewer.unwrap().id, "U_1");
    }
}
