//! The Triage tab's send (NEX-424, ADR 0019 for a batch): read every
//! staged issue again and plan its writes against what GitHub says now
//! (prepare); the user confirms once; then each write is sent once, one
//! at a time, through the issue write core (`issue_writes`, NEX-425).
//!
//! An issue that changed since the user decided (its `updatedAt` moved)
//! is held unless the user keeps it. A lost answer (a timeout, a 5xx), a
//! rate limit or a refused token stops the batch: what was sent is
//! reported, the rest is not sent. A write GitHub refuses for want of
//! permission stops the rest of its repo's issues; another refusal stops
//! only its issue.

use ngt_proto::IssueId;

use super::{Batch, BatchIssue, CloseWhy, Outcome, Sent, SentIssue, Staged, Write};
use crate::cache::Cache;
use crate::issue_writes::{self, CloseReason, Context, Kind, Request, Step};
use crate::provider::Provider;
use crate::{Error, Result};

/// One issue's plan, as the prepare step made it. Only a plan the
/// session holds is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub id: IssueId,
    /// The staged decision it sends: claimed by its place and time
    /// before the first write (review of #610).
    pub seq: i64,
    pub decided_at_ms: i64,
    /// `owner/name`, as the prepare step read it: the send reads the
    /// issue's `updatedAt` again by it.
    pub full_name: String,
    pub node_id: String,
    pub steps: Vec<Step>,
    /// The step's words, one per step, in order.
    pub lines: Vec<String>,
    pub writes: Vec<Write>,
    /// The repo's "needs info" ask is among the writes (rule 2's local
    /// state when sent).
    pub asks: bool,
    /// The issue's `updatedAt` at the prepare step.
    pub updated: String,
}

/// The batch to show, and the plans behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub batch: Batch,
    pub plans: Vec<Plan>,
}

/// What the prepare step asks the host for one decision's writes.
pub(super) fn ask_of(full_name: &str, number: u64, writes: &[Write]) -> Result<issue_writes::Ask> {
    let mut ask = issue_writes::Ask {
        full_name: full_name.to_owned(),
        number,
        labels: Vec::new(),
        logins: Vec::new(),
        duplicate_of: None,
        transfer_to: None,
        issue_type: None,
    };
    let push = |list: &mut Vec<String>, name: &str| {
        if !list.iter().any(|x| x.eq_ignore_ascii_case(name)) {
            list.push(name.to_owned());
        }
    };
    for w in writes {
        match w {
            Write::AddLabels { names } | Write::RemoveLabels { names } => {
                for n in names {
                    push(&mut ask.labels, n);
                }
            }
            Write::Assign { logins } => {
                for l in logins {
                    push(&mut ask.logins, l);
                }
            }
            Write::Close {
                duplicate_of: Some(d),
                ..
            } => {
                // It names a repo: never in the log (#645).
                let Ok(crate::grammar::IssueTarget::Ref {
                    full_name, number, ..
                }) = crate::grammar::IssueTarget::parse(d)
                else {
                    return Err(Error::WriteRefused(format!(
                        "`{}` is not owner/repo#123",
                        crate::text::clean(d)
                    )));
                };
                ask.duplicate_of = Some((full_name, number));
            }
            Write::Transfer { to } => ask.transfer_to = Some(to.clone()),
            Write::SetType { name } => ask.issue_type = Some(name.clone()),
            _ => {}
        }
    }
    Ok(ask)
}

/// The write core's request for one triage write; `None`: a step only
/// the Triage tab has (`issue_writes::plan_triage`).
fn request(w: &Write) -> Option<Request> {
    let mut r = Request::default();
    match w {
        Write::Comment { body, .. } => {
            r.kind = Some(Kind::Comment);
            r.body = Some(body.clone());
        }
        Write::AddLabels { names } => {
            r.kind = Some(Kind::Label);
            r.add = names.clone();
        }
        Write::RemoveLabels { names } => {
            r.kind = Some(Kind::Label);
            r.remove = names.clone();
        }
        Write::Assign { logins } => {
            r.kind = Some(Kind::Assign);
            r.add = logins.clone();
        }
        Write::Unassign { logins } => {
            r.kind = Some(Kind::Assign);
            r.remove = logins.clone();
        }
        Write::Close { why, duplicate_of } => {
            r.kind = Some(Kind::Close);
            r.reason = Some(match why {
                CloseWhy::Completed => CloseReason::Completed,
                CloseWhy::NotPlanned => CloseReason::NotPlanned,
                CloseWhy::Duplicate => CloseReason::Duplicate,
            });
            r.duplicate_of = duplicate_of.clone();
        }
        Write::Reopen => r.kind = Some(Kind::Reopen),
        Write::Transfer { to } => {
            r.kind = Some(Kind::Transfer);
            r.to = Some(to.clone());
        }
        Write::SetType { .. } | Write::Minimize { .. } | Write::Lock | Write::Unlock => {
            return None;
        }
    }
    Some(r)
}

/// One decision's steps against the issue as GitHub has it now, with
/// their words and what else happens; or why it cannot go.
fn plan_of(writes: &[Write], ctx: &Context) -> Result<(Vec<Step>, Vec<String>, Vec<String>)> {
    let mut steps = Vec::new();
    let mut lines = Vec::new();
    let mut notes = Vec::new();
    for w in writes {
        match request(w) {
            Some(req) => {
                let planned = issue_writes::build(&req, ctx)?;
                // `build`'s words: the first per step; the rest (who sends,
                // the issue's state, a transfer's audience) are notes.
                let n = planned.steps.len();
                let mut words = planned.lines.into_iter();
                for _ in 0..n {
                    lines.push(words.next().unwrap_or_default());
                }
                for l in words {
                    if !l.starts_with("as ") && !notes.contains(&l) {
                        notes.push(l);
                    }
                }
                steps.extend(planned.steps);
            }
            None => {
                let (s, words) = issue_writes::plan_triage(w, ctx)?;
                steps.extend(s);
                lines.extend(words);
            }
        }
    }
    Ok((steps, lines, notes))
}

/// The decision that takes back the steps sent, and what of them it does
/// not take back, in words. From the steps, not the decision: a label or
/// an assignee that was there before the send is in no step, and stays
/// (review of #734). None for a reopen (a second close would be a new
/// decision) and a transfer (the issue is another one then).
pub(super) fn taken_back(steps: &[Step]) -> (Vec<Write>, Vec<&'static str>) {
    if (steps.iter()).any(|s| matches!(s, Step::Reopen | Step::Transfer { .. })) {
        return Default::default();
    }
    let names = |l: &[issue_writes::Named]| l.iter().map(|n| n.name.clone()).collect();
    let mut inverse = Vec::new();
    let mut stays = Vec::new();
    for s in steps {
        let mut stay = |words| {
            if !stays.contains(&words) {
                stays.push(words);
            }
        };
        match s {
            Step::AddLabels(l) => inverse.push(Write::RemoveLabels { names: names(l) }),
            Step::RemoveLabels(l) => inverse.push(Write::AddLabels { names: names(l) }),
            Step::AddAssignees(l) => inverse.push(Write::Unassign { logins: names(l) }),
            Step::RemoveAssignees(l) => inverse.push(Write::Assign { logins: names(l) }),
            Step::Close { duplicate, .. } => {
                inverse.push(Write::Reopen);
                if duplicate.is_some() {
                    stay("the duplicate mark (whether GitHub drops it is not known)");
                }
            }
            Step::Lock => inverse.push(Write::Unlock),
            Step::Unlock => inverse.push(Write::Lock),
            Step::Comment { .. } => stay("the comment"),
            Step::SetType(_) => stay("the type"),
            Step::Minimize { .. } => stay("the hidden comments"),
            Step::Reopen | Step::Transfer { .. } => {}
        }
    }
    if inverse.is_empty() {
        stays.clear();
    }
    (inverse, stays)
}

/// What changed after `since_ms`, in words: who closed it, else the
/// newest comment, who, as what, when. A close before `since_ms` is what
/// the decision saw.
fn what_changed(
    detail: &crate::issues::IssueDetailRecord,
    since_ms: i64,
    now_ms: i64,
) -> Option<String> {
    use crate::text::clean;
    let i = &detail.issue;
    if i.state == ngt_proto::IssueState::Closed && i.closed_at_ms > Some(since_ms) {
        let by = i
            .closer
            .as_ref()
            .and_then(|c| c.actor.as_ref())
            .map_or_else(|| "someone".to_owned(), |a| clean(&a.login));
        return Some(format!("{by} closed it"));
    }
    let c = detail
        .comments
        .iter()
        .rev()
        .find(|c| c.created_at_ms > since_ms)?;
    let who = match (c.author_kind, c.author_association.as_str()) {
        (ngt_proto::AuthorKind::Bot, _) => "bot",
        (_, "OWNER" | "MEMBER" | "COLLABORATOR") => "member",
        _ if c.author_login == i.author_login => "reporter",
        _ => "other",
    };
    let mins = (now_ms - c.created_at_ms).max(0) / 60_000;
    let ago = if mins < 1 {
        "just now".to_owned()
    } else if mins < 60 {
        format!("{mins}m ago")
    } else if mins < 48 * 60 {
        format!("{}h ago", mins / 60)
    } else {
        format!("{}d ago", mins / 1440)
    };
    Some(format!(
        "{} ({who}) commented {ago}",
        clean(c.author_login.as_deref().unwrap_or("ghost"))
    ))
}

/// The prepare step: read every staged issue again (1 point each, and 1
/// for each name its writes need) and plan its writes. An issue that
/// changed since the decision is read whole once more, to say what
/// changed. A rate limit or a refused token stops it: nothing is sent.
pub async fn prepare<P: Provider>(
    provider: &P,
    cache: &Cache,
    staged: Vec<Staged>,
    needs_info: &std::collections::HashMap<u64, Option<String>>,
    clock: crate::session::Clock,
) -> Result<Prepared> {
    let mut batch = Batch {
        read_at_ms: clock(),
        viewer: cache.login().to_owned(),
        issues: Vec::new(),
    };
    let mut plans = Vec::new();
    for s in staged {
        let stored = cache.issue(s.issue.clone()).await?;
        let Some(stored) = stored else {
            batch.issues.push(BatchIssue {
                id: s.issue.clone(),
                reference: s.issue.to_string(),
                title: String::new(),
                lines: Vec::new(),
                notes: Vec::new(),
                leaves: Vec::new(),
                writes: s.writes.clone(),
                changed: None,
                refused: Some("the issue is not in the cache any more: read the tab again".into()),
            });
            continue;
        };
        let r = &stored.record;
        let reference = format!("{}#{}", r.repo.full_name, r.number);
        let mut item = BatchIssue {
            id: s.issue.clone(),
            reference: reference.clone(),
            title: r.title.clone(),
            lines: Vec::new(),
            notes: Vec::new(),
            leaves: s.leaves(),
            writes: s.writes.clone(),
            changed: None,
            refused: None,
        };
        let ask = match ask_of(&r.repo.full_name, r.number, &s.writes) {
            Ok(a) => a,
            Err(e) => {
                item.refused = Some(e.to_string());
                batch.issues.push(item);
                continue;
            }
        };
        let ctx = match provider.issue_write_context(&ask).await {
            Ok(c) => c,
            Err(e) if e.stops_all() => return Err(e),
            Err(e) => {
                item.refused = Some(e.to_string());
                batch.issues.push(item);
                continue;
            }
        };
        // A renamed repo, or another repo with its old name, never gets
        // the write: the stable ID names the repo by its numeric ID.
        if ctx.repo.db_id != s.issue.repo_db_id || ctx.issue.number != s.issue.number {
            item.refused = Some(format!(
                "{} is another issue on GitHub now (the repo was renamed, or another repo has \
                 its name)",
                crate::text::clean(&reference)
            ));
            batch.issues.push(item);
            continue;
        }
        if ctx.issue.updated_at != s.seen_updated {
            let started = clock();
            item.changed = Some(match provider.issue_detail(&ctx.issue.node_id).await {
                Ok(detail) => {
                    // From what the decision saw: an inverse is staged
                    // any time after the send it takes back.
                    let since = crate::time::parse_ms(&s.seen_updated).unwrap_or(s.decided_at_ms);
                    let words = what_changed(&detail, since, clock()).unwrap_or_else(|| {
                        format!("updated on GitHub at {}", ctx.issue.updated_at)
                    });
                    if let Err(e) = cache
                        .record_issue_detail(started, detail, Some(s.issue.clone()))
                        .await
                    {
                        tracing::warn!("cannot store the issue read again: {}", e.log_text());
                    }
                    words
                }
                Err(e) if e.stops_all() => return Err(e),
                Err(_) => format!("updated on GitHub at {}", ctx.issue.updated_at),
            });
        }
        match plan_of(&s.writes, &ctx) {
            Ok((steps, lines, notes)) => {
                let info = needs_info.get(&s.issue.repo_db_id).cloned().flatten();
                let asks = s.writes.iter().any(|w| match w {
                    Write::AddLabels { names } => info
                        .as_deref()
                        .is_some_and(|l| names.iter().any(|n| n.eq_ignore_ascii_case(l))),
                    Write::Comment { asks_info, .. } => *asks_info,
                    _ => false,
                });
                item.lines = lines.clone();
                item.notes = notes;
                plans.push(Plan {
                    id: s.issue.clone(),
                    seq: s.seq,
                    decided_at_ms: s.decided_at_ms,
                    full_name: ctx.repo.full_name.clone(),
                    node_id: ctx.issue.node_id.clone(),
                    steps,
                    lines,
                    writes: s.writes.clone(),
                    asks,
                    updated: ctx.issue.updated_at.clone(),
                });
            }
            Err(e) => item.refused = Some(e.to_string()),
        }
        batch.issues.push(item);
    }
    Ok(Prepared { batch, plans })
}

/// Whether the issue changed on GitHub since the prepare step read it:
/// its `updatedAt` read again (1 point), just before its first write
/// (review of #610: the dialog can stay open for minutes). `Some`: why
/// it is not sent.
async fn changed_since<P: Provider>(provider: &P, plan: &Plan) -> Result<Option<String>> {
    let ask = issue_writes::Ask {
        full_name: plan.full_name.clone(),
        number: plan.id.number,
        labels: Vec::new(),
        logins: Vec::new(),
        duplicate_of: None,
        transfer_to: None,
        issue_type: None,
    };
    let ctx = provider.issue_write_context(&ask).await?;
    Ok((ctx.repo.db_id != plan.id.repo_db_id
        || ctx.issue.node_id != plan.node_id
        || ctx.issue.updated_at != plan.updated)
        .then(|| {
            "not sent: it changed on GitHub after the dialog showed it; w reads it again".to_owned()
        }))
}

/// A claimed decision of which nothing was sent: staged again.
async fn give_back(cache: &Cache, plan: &Plan) {
    if let Err(e) = cache.release_triage(plan.id.clone(), plan.seq, false).await {
        tracing::warn!("cannot stage the decision again: {}", e.log_text());
    }
}

/// Send the prepared plans once each, in order, without the issues in
/// `held`. Before an issue's first write its decision is claimed in the
/// cache (`Cache::claim_triage`): one another send (another ngt on the
/// same cache) claimed, sent, dropped or changed is not sent. After each
/// issue: a decision of which anything went out leaves for good (also
/// after a lost answer: ngt never sends it again by itself); one of which
/// nothing went out is staged again. A send that stops between the two
/// (a crash, a quit) leaves the claim: the tab shows it as "may have gone
/// out", never as staged. The issue is read again so the views show what
/// GitHub says. `progress` hears of each issue sent. A lost answer, a
/// refused token or a rate limit stops the rest.
pub async fn send<P: Provider>(
    provider: &P,
    cache: &Cache,
    plans: &[Plan],
    held: &[IssueId],
    clock: crate::session::Clock,
    progress: &(dyn Fn(&Sent) + Sync),
) -> Sent {
    let mut sent = Sent::default();
    let mut stop: Option<String> = None;
    // Repos where GitHub refused a write for want of permission (or an
    // organization keeps the repo from the token): their other issues
    // would get the same answer (review of #610).
    let mut refused: std::collections::HashMap<u64, String> = std::collections::HashMap::new();
    for plan in plans {
        let reference = cache
            .issue(plan.id.clone())
            .await
            .ok()
            .flatten()
            .map_or_else(
                || plan.id.to_string(),
                |i| format!("{}#{}", i.record.repo.full_name, i.record.number),
            );
        if held.contains(&plan.id) {
            sent.issues.push(SentIssue {
                id: plan.id.clone(),
                reference,
                steps: plan
                    .lines
                    .iter()
                    .map(|l| {
                        (
                            l.clone(),
                            Outcome::NotSent("held: it changed since you decided".into()),
                        )
                    })
                    .collect(),
                updated: plan.updated.clone(),
                inverse: Vec::new(),
                stays: Vec::new(),
                refresh_failed: None,
            });
            progress(&sent);
            continue;
        }
        let not_sent = |why: &str| -> Vec<Outcome> {
            plan.steps
                .iter()
                .map(|_| Outcome::NotSent(why.to_owned()))
                .collect()
        };
        // Claim the decision before its first write (review of #610).
        let claimed = match (&stop, refused.get(&plan.id.repo_db_id)) {
            (Some(why), _) | (None, Some(why)) => Err(why.clone()),
            (None, None) => {
                match cache
                    .claim_triage(plan.id.clone(), plan.seq, plan.decided_at_ms)
                    .await
                {
                    Ok(true) => match changed_since(provider, plan).await {
                        Ok(None) => Ok(()),
                        Ok(Some(why)) => {
                            give_back(cache, plan).await;
                            Err(why)
                        }
                        Err(e) => {
                            give_back(cache, plan).await;
                            sent.token_refused |= crate::session::token_refused(&e);
                            if e.is_org_denial() {
                                refused.insert(
                                plan.id.repo_db_id,
                                format!("not sent: GitHub keeps {reference}'s repo from the token: {e}"),
                            );
                            } else if e.stops_all() {
                                stop = Some(format!(
                                    "not sent: the batch stopped before {reference}: {e}"
                                ));
                            }
                            Err(format!("not sent: the read before the send failed: {e}"))
                        }
                    },
                    Ok(false) => Err("not sent: another send took this decision, or it changed \
                                  since the dialog showed: read the tab again"
                        .to_owned()),
                    Err(e) => Err(format!("not sent: {e}")),
                }
            }
        };
        let (outcomes, failed) = match &claimed {
            Err(why) => (not_sent(why), None),
            Ok(()) => {
                issue_writes::send_steps(provider, &plan.node_id, &plan.steps, "triage").await
            }
        };
        let tried = claimed.is_ok();
        if let Some(e) = &failed {
            sent.token_refused |= crate::session::token_refused(e);
            // A permission is per repo: GitHub's refusal for want of it
            // (or an organization's denial) stops that repo's issues; the
            // other repos' still go. Another refusal stops only its issue.
            // A lost answer, a rate limit, a refused token or read-only
            // mode stops the rest.
            if e.is_no_permission() || e.is_org_denial() {
                refused.insert(
                    plan.id.repo_db_id,
                    format!("not sent: GitHub refused a write on {reference} for want of permission: {e}"),
                );
            }
            let stops = e.may_have_applied()
                || (e.code() == crate::ErrorCode::Auth && !e.is_org_denial())
                || matches!(
                    e.code(),
                    crate::ErrorCode::RateLimited | crate::ErrorCode::ReadOnly
                );
            if stops {
                stop = Some(format!(
                    "not sent: the batch stopped after {reference}: {e}"
                ));
            }
        }
        let all_sent = outcomes.iter().all(|o| *o == Outcome::Sent);
        let any_sent_or_unknown = outcomes
            .iter()
            .any(|o| matches!(o, Outcome::Sent | Outcome::Unknown(_)));
        // The decision leaves for good once anything of it went out:
        // never sent twice by ngt. A decision nothing of which applied is
        // staged again, with the error, to edit or send again.
        if tried
            && let Err(e) = cache
                .release_triage(plan.id.clone(), plan.seq, any_sent_or_unknown)
                .await
        {
            tracing::warn!("cannot end the decision's send: {}", e.log_text());
        }
        if tried
            && plan.asks
            && all_sent
            && let Err(e) = cache.record_triage_ask(plan.id.clone(), clock()).await
        {
            tracing::warn!("cannot store the ask: {}", e.log_text());
        }
        // What was sent, taken back as a new decision (`u`).
        let (inverse, stays) = match all_sent {
            true => taken_back(&plan.steps),
            false => Default::default(),
        };
        let mut updated = plan.updated.clone();
        let refresh_failed = if tried {
            let started = clock();
            match provider.issue_detail(&plan.node_id).await {
                Ok(d) => {
                    updated.clone_from(&d.issue.host_updated_at);
                    cache
                        .record_issue_detail(started, d, Some(plan.id.clone()))
                        .await
                        .err()
                        .map(|e| e.to_string())
                }
                Err(e) => Some(e.to_string()),
            }
        } else {
            None
        };
        sent.issues.push(SentIssue {
            id: plan.id.clone(),
            reference,
            steps: plan.lines.iter().cloned().zip(outcomes).collect(),
            inverse,
            stays,
            updated,
            refresh_failed,
        });
        progress(&sent);
    }
    sent.stopped = stop;
    sent.done = true;
    sent
}
