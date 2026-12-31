//! The viewer's Viewed marks, set from the diff (NEX-297, founder
//! 2026-11-03: D3): marks wait in gic while the user reads, and one dialog
//! sends them when the diff leaves. The same three steps as a review write
//! (ADR 0019): prepare reads the PR's head, the user confirms the files,
//! and the marks are sent once. After it the marks are read again: they
//! say what the host holds.

use gic_proto::{PrId, PrRef};

use crate::diff::{Viewed, ViewedFiles};
use crate::provider::Provider;
use crate::{Error, Result};

/// Files one request marks at most: one mutation per file in it. GitHub's
/// own VS Code extension sends these mutations in batches of 50, since
/// more risk GitHub's 10 s limit on a request (`BATCH_SIZE` in its
/// `pullRequestModel.ts`, read 2026-11-24). A host that stops a batch
/// there gives a lost answer.
pub const BATCH: usize = 50;

/// What to do with a file's mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub path: String,
    /// Mark it Viewed, or take the mark back.
    pub viewed: bool,
}

/// The marks of one PR, bound to the head the user read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub pr: PrId,
    pub pr_ref: PrRef,
    /// The PR's host ID.
    pub node_id: String,
    /// The head of the diff the user read.
    pub head_oid: String,
    pub marks: Vec<Mark>,
}

/// The host's answer to one request of marks.
#[derive(Debug)]
pub struct Answer {
    /// Per mark asked for, in order.
    pub files: Vec<Result<()>>,
    /// The PR's head as the host set the marks; `None`: it set none.
    pub head_oid: Option<String>,
}

/// What became of one mark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The host took it, or the marks read after it show it.
    Done,
    /// The answer was lost, and the marks read after it do not show the
    /// mark: it may still come. Never sent again by itself; to send it
    /// again is safe.
    Unknown(String),
    /// The host refused it: the old mark stays.
    Failed(String),
    /// Not set: a rate limit, a refused token, a missing permission, a
    /// lost answer or a moved PR stopped the send. The old mark stays.
    NotSent(String),
}

/// What became of the marks sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    pub files: Vec<(Mark, Outcome)>,
    /// The PR got new commits while its marks were sent: the head the
    /// host had then.
    pub moved_to: Option<String>,
    /// The host refused the token: the rest was not sent.
    pub token_refused: bool,
}

impl Sent {
    /// Nothing went to the host.
    pub fn none_sent(&self) -> bool {
        self.files
            .iter()
            .all(|(_, o)| matches!(o, Outcome::NotSent(_)))
    }

    /// The files that are not marked, by why, in order: 3,000 refused
    /// files are one line, not 3,000 (review of #656).
    pub fn problems(&self) -> Vec<(String, Vec<&str>)> {
        let mut out: Vec<(String, Vec<&str>)> = Vec::new();
        let mut at = std::collections::HashMap::new();
        for (mark, outcome) in &self.files {
            let why = match outcome {
                Outcome::Done => continue,
                Outcome::Failed(why) => why.clone(),
                Outcome::NotSent(why) => format!("not sent: {why}"),
                Outcome::Unknown(why) => format!("not known: {why}"),
            };
            let k = *at.entry(why.clone()).or_insert_with(|| {
                out.push((why, Vec::new()));
                out.len() - 1
            });
            out[k].1.push(&mark.path);
        }
        out
    }

    pub fn done(&self) -> usize {
        self.files
            .iter()
            .filter(|(_, o)| *o == Outcome::Done)
            .count()
    }
}

/// Files a confirmation names at most.
pub const SHOWN: usize = 8;

/// `2 files Viewed and 1 file not Viewed`.
fn words(marks: &[Mark]) -> String {
    let on = marks.iter().filter(|m| m.viewed).count();
    let count = |n: usize, what: &str| {
        let files = if n == 1 { "file" } else { "files" };
        (n > 0).then(|| format!("{n} {files} {what}"))
    };
    [count(on, "Viewed"), count(marks.len() - on, "not Viewed")]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" and ")
}

/// The first lines of the confirmation: the question, the PR and the
/// commit. The files follow, as the screen has room.
pub fn describe(plan: &Plan) -> Vec<String> {
    let short: String = plan.head_oid.chars().take(12).collect();
    let lines = vec![
        format!("Mark {} on GitHub?", words(&plan.marks)),
        format!("{} at commit {short}", plan.pr_ref),
    ];
    lines
}

/// What an approve's confirmation says of the marks sent after it.
pub fn also(plan: &Plan) -> String {
    format!(
        "Then, once GitHub has the approval: mark {}.",
        words(&plan.marks)
    )
}

/// Whether the marks go with an approve: GitHub's head is the one the
/// user read, and it is the commit that is approved. GitHub keeps the
/// commit a pending review was started on.
pub fn goes_with(plan: &Plan, context: &crate::review::WriteContext) -> bool {
    let approved = match &context.pending {
        Some(p) => p.commit_oid.as_deref(),
        None => Some(context.head_oid.as_str()),
    };
    context.head_oid == plan.head_oid && approved == Some(plan.head_oid.as_str())
}

/// Read what the marks depend on: the PR's head. `Some`: why they are not
/// sent. Nothing is sent here.
pub async fn prepare<P: Provider>(provider: &P, plan: &Plan) -> Result<Option<String>> {
    let head = provider.write_context(&plan.node_id, None).await?.head_oid;
    Ok((head != plan.head_oid).then(|| moved(plan, &head)))
}

/// Why marks are not sent: the PR's head is `head` now.
pub fn moved(plan: &Plan, head: &str) -> String {
    let short = |oid: &str| oid.chars().take(7).collect::<String>();
    format!(
        "the PR has new commits ({} then, {} now): the marks are for the files you read",
        short(&plan.head_oid),
        short(head)
    )
}

/// The next request would get the same answer: the send stops.
fn stops(e: &Error) -> bool {
    e.stops_all()
        || e.is_no_permission()
        || e.is_org_denial()
        || e.code() == crate::ErrorCode::ReadOnly
        // A token without the scope, or a repo that refuses it.
        || matches!(e, Error::Host { message, .. } if message.starts_with("HTTP 403"))
}

/// What an error means for the marks it answers.
fn outcome_of(e: &Error) -> Outcome {
    if e.may_have_applied() {
        Outcome::Unknown(format!("the answer was lost ({e})"))
    } else if e.stops_all() || e.is_org_denial() || e.code() == crate::ErrorCode::ReadOnly {
        Outcome::NotSent(e.to_string())
    } else {
        Outcome::Failed(e.to_string())
    }
}

/// Send the marks of a prepared plan, each once. The PR's head is read
/// again before each request: GitHub takes no expected head for these
/// mutations, and the user can have read the question for a while. After
/// a moved PR, a lost answer or an answer that the next request gets too,
/// the rest is not sent.
pub async fn send<P: Provider>(provider: &P, plan: &Plan) -> Sent {
    let mut sent = Sent {
        files: Vec::with_capacity(plan.marks.len()),
        moved_to: None,
        token_refused: false,
    };
    let mut stopped: Option<String> = None;
    for marks in plan.marks.chunks(BATCH) {
        if stopped.is_none() {
            stopped = match prepare(provider, plan).await {
                Ok(why) => why,
                Err(e) => {
                    sent.token_refused |= crate::session::token_refused(&e);
                    Some(format!("the PR's head was not read ({e})"))
                }
            };
        }
        if let Some(why) = &stopped {
            let not = |m: &Mark| (m.clone(), Outcome::NotSent(why.clone()));
            sent.files.extend(marks.iter().map(not));
            continue;
        }
        let mut token_refused = false;
        let mut stop = |e: &Error| {
            token_refused |= crate::session::token_refused(e);
            if e.may_have_applied() {
                stopped = Some("stopped after a lost answer".into());
            } else if stops(e) {
                stopped.get_or_insert_with(|| format!("stopped after {e}"));
            }
        };
        match provider.set_viewed(&plan.node_id, marks).await {
            Ok(answer) => {
                for (m, result) in marks.iter().zip(answer.files) {
                    let outcome = match result {
                        Ok(()) => Outcome::Done,
                        Err(e) => {
                            stop(&e);
                            outcome_of(&e)
                        }
                    };
                    sent.files.push((m.clone(), outcome));
                }
                if let Some(head) = answer.head_oid.filter(|h| *h != plan.head_oid) {
                    stopped = Some("the PR got new commits".into());
                    sent.moved_to = Some(head);
                }
            }
            Err(e) => {
                stop(&e);
                let outcome = outcome_of(&e);
                sent.files
                    .extend(marks.iter().map(|m| (m.clone(), outcome.clone())));
            }
        }
        sent.token_refused |= token_refused;
    }
    sent
}

/// `sent` with the marks read after it, when the PR's head is still the
/// plan's: a mark the host shows is set, whatever the answer said. A mark
/// it does not show leaves the outcome as it was: a lost answer can still
/// come true.
pub fn settle(plan: &Plan, mut sent: Sent, marks: &ViewedFiles) -> Sent {
    if marks.head_oid != plan.head_oid {
        return sent;
    }
    let by_path: std::collections::HashMap<&str, Viewed> =
        marks.files.iter().map(|(p, v)| (p.as_str(), *v)).collect();
    for (mark, outcome) in &mut sent.files {
        let now = by_path.get(mark.path.as_str());
        if now.is_some_and(|now| (*now == Viewed::Viewed) == mark.viewed) {
            *outcome = Outcome::Done;
        }
    }
    sent
}

/// Why a plan the session did not prepare is not sent.
pub fn not_prepared() -> Error {
    Error::Usage("the marks were not prepared for this account; nothing was sent".into())
}
