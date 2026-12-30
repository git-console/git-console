//! Issue writes from the command line (NEX-425): `gic issue comment`,
//! `label`, `assign`, `close`, `reopen` and `transfer`. The three steps
//! of ADR 0019, as for the review writes (`writes.rs`): prepare (read the
//! issue and what the write names), confirm (a dry run prints the plan
//! and its ID; `--confirm <plan_id>` sends), send once.
//!
//! The plan ID binds the write to the issue as the dry run read it: its
//! update time, state, labels and assignees. When the issue changed since
//! (a comment, a label, a close), the plan is stale and nothing is sent.

use gic_proto::{AccountId, IssueId, IssueState};

use crate::cache::Cache;
use crate::grammar::IssueTarget;
use crate::provider::Provider;
use crate::sent_plans::{self, Before, Known, SentPlans};
use crate::{Error, Result};

/// A kind of issue write, as the grammar names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Comment,
    Label,
    Assign,
    Close,
    Reopen,
    Transfer,
}

impl Kind {
    /// The command, as the grammar spells it.
    pub fn command(self) -> &'static str {
        match self {
            Self::Comment => "issue comment",
            Self::Label => "issue label",
            Self::Assign => "issue assign",
            Self::Close => "issue close",
            Self::Reopen => "issue reopen",
            Self::Transfer => "issue transfer",
        }
    }

    /// The action word of the records.
    pub fn action(self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::Label => "label",
            Self::Assign => "assign",
            Self::Close => "close",
            Self::Reopen => "reopen",
            Self::Transfer => "transfer",
        }
    }
}

/// Why an issue closes: GitHub's `IssueClosedStateReason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
#[value(rename_all = "snake_case")]
pub enum CloseReason {
    /// Done: fixed, answered or shipped.
    Completed,
    /// Will not be done.
    NotPlanned,
    /// The same as another issue (with --duplicate-of).
    Duplicate,
}

impl CloseReason {
    /// The word in the records.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::NotPlanned => "not_planned",
            Self::Duplicate => "duplicate",
        }
    }

    /// GitHub's enum value.
    pub fn host(self) -> &'static str {
        match self {
            Self::Completed => "COMPLETED",
            Self::NotPlanned => "NOT_PLANNED",
            Self::Duplicate => "DUPLICATE",
        }
    }
}

/// What the command asks for, before the host is read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Request {
    pub kind: Option<Kind>,
    /// The text of a comment, as given (checked here).
    pub body: Option<String>,
    /// Labels or logins to add.
    pub add: Vec<String>,
    /// Labels or logins to remove.
    pub remove: Vec<String>,
    /// `close --reason`; `None`: completed, or duplicate with
    /// `--duplicate-of`.
    pub reason: Option<CloseReason>,
    /// `close --duplicate-of`, as given.
    pub duplicate_of: Option<String>,
    /// `transfer`: the repo to move the issue to, `owner/name`.
    pub to: Option<String>,
}

/// What the prepare step asks the host: the issue, and what the write
/// names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub full_name: String,
    pub number: u64,
    /// Label names to look up in the issue's repo.
    pub labels: Vec<String>,
    /// Logins to look up among the people the repo can assign.
    pub logins: Vec<String>,
    /// The issue this one duplicates: `owner/name` and number.
    pub duplicate_of: Option<(String, u64)>,
    /// The repo a transfer goes to.
    pub transfer_to: Option<String>,
    /// An issue type to look up in the issue's repo (the Triage tab's
    /// accept, NEX-424).
    pub issue_type: Option<String>,
}

/// A repo as the prepare step read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoFacts {
    pub db_id: u64,
    pub node_id: String,
    pub full_name: String,
    /// The owner's login, as GitHub names it.
    pub owner: String,
    pub is_private: bool,
    /// GitHub's `viewerPermission`, verbatim (`READ`, `TRIAGE`, `WRITE`,
    /// `MAINTAIN`, `ADMIN`); `None`: GitHub gave none.
    pub viewer_permission: Option<String>,
    pub has_issues: bool,
    pub archived: bool,
}

/// A label or an account, by its node ID and its name or login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub id: String,
    pub name: String,
}

/// The issue as the prepare step read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueFacts {
    pub node_id: String,
    pub number: u64,
    pub state: IssueState,
    /// GitHub's `stateReason`, verbatim; `None`: none given.
    pub state_reason: Option<String>,
    /// The host's `updatedAt`, verbatim: a comment, a label or a close
    /// moves it.
    pub updated_at: String,
    pub locked: bool,
    /// The first 100 labels; `labels_total` is GitHub's count.
    pub labels: Vec<Named>,
    pub labels_total: u64,
    /// The first 100 assignees (people and bots).
    pub assignees: Vec<Named>,
    pub assignees_total: u64,
}

/// The issue another one duplicates, as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateFacts {
    pub node_id: String,
    pub full_name: String,
    pub number: u64,
}

/// What the prepare step read (1 point, and 1 for each name looked up).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub viewer: String,
    pub repo: RepoFacts,
    pub issue: IssueFacts,
    /// Each asked label name and the repo's label of that name; `None`:
    /// the repo has none.
    pub labels: Vec<(String, Option<Named>)>,
    /// Each asked login and the person the repo can assign; `None`: not
    /// among them.
    pub users: Vec<(String, Option<Named>)>,
    /// Asked logins not found because GitHub's list of matches was cut:
    /// not known, never "cannot be assigned".
    pub users_cut: Vec<String>,
    /// The issue `duplicate_of` names; inner `None`: GitHub has no such
    /// issue for this token (or it is a pull request).
    pub duplicate: Option<Option<DuplicateFacts>>,
    /// The repo a transfer goes to; inner `None`: not found.
    pub target: Option<Option<RepoFacts>>,
    /// The issue type asked for, by its name; inner `None`: the repo has
    /// no enabled type of that name (NEX-424).
    pub issue_type: Option<Option<Named>>,
}

/// One mutation of a write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Comment {
        body: String,
    },
    AddLabels(Vec<Named>),
    RemoveLabels(Vec<Named>),
    AddAssignees(Vec<Named>),
    RemoveAssignees(Vec<Named>),
    Close {
        reason: CloseReason,
        duplicate: Option<DuplicateFacts>,
    },
    Reopen,
    Transfer {
        to: RepoFacts,
    },
    /// Set the issue's type (the Triage tab's accept, NEX-424).
    SetType(Named),
    /// Hide one comment (the Triage tab's `!`, NEX-424). GitHub cannot
    /// hide an issue's description: only comments are `Minimizable`.
    Minimize {
        comment: String,
        classifier: crate::triage::Minimize,
    },
    /// Lock the conversation as spam, or unlock it (NEX-424).
    Lock,
    Unlock,
}

impl Step {
    /// GitHub's mutation, as the records name the step.
    pub fn mutation(&self) -> &'static str {
        match self {
            Self::Comment { .. } => "addComment",
            Self::AddLabels(_) => "addLabelsToLabelable",
            Self::RemoveLabels(_) => "removeLabelsFromLabelable",
            Self::AddAssignees(_) => "addAssigneesToAssignable",
            Self::RemoveAssignees(_) => "removeAssigneesFromAssignable",
            Self::Close { .. } => "closeIssue",
            Self::Reopen => "reopenIssue",
            Self::Transfer { .. } => "transferIssue",
            Self::SetType(_) => "updateIssueIssueType",
            Self::Minimize { .. } => "minimizeComment",
            Self::Lock => "lockLockable",
            Self::Unlock => "unlockLockable",
        }
    }

    /// What the step sends, for the plan ID: IDs, never only names.
    fn parts(&self) -> String {
        let ids = |list: &[Named]| {
            let mut ids: Vec<&str> = list.iter().map(|n| n.id.as_str()).collect();
            ids.sort_unstable();
            ids.join(",")
        };
        match self {
            Self::Comment { body } => format!("comment {body}"),
            Self::AddLabels(l) => format!("add labels {}", ids(l)),
            Self::RemoveLabels(l) => format!("remove labels {}", ids(l)),
            Self::AddAssignees(l) => format!("add assignees {}", ids(l)),
            Self::RemoveAssignees(l) => format!("remove assignees {}", ids(l)),
            Self::Close { reason, duplicate } => format!(
                "close {} {}",
                reason.host(),
                duplicate.as_ref().map_or("", |d| d.node_id.as_str())
            ),
            Self::Reopen => "reopen".into(),
            Self::Transfer { to } => format!("transfer {}", to.node_id),
            Self::SetType(t) => format!("type {}", t.id),
            Self::Minimize {
                comment,
                classifier,
            } => format!("minimize {comment} {}", classifier.host()),
            Self::Lock => "lock".into(),
            Self::Unlock => "unlock".into(),
        }
    }
}

/// A write, planned: its steps, in the order they are sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub kind: Kind,
    pub steps: Vec<Step>,
    /// What the dry run says, as the TUI's confirmation will.
    pub lines: Vec<String>,
    /// Parts of the request that change nothing and are left out (a
    /// label the issue has already).
    pub skipped: Vec<String>,
    pub body: Option<String>,
    pub spaces_replaced: usize,
}

/// What a step did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The host said it was done.
    Sent,
    /// The answer was lost; the step may or may not have happened.
    Unknown(String),
    /// The host refused it; nothing of it applied.
    Failed(String),
    /// Not sent: an earlier step failed.
    NotSent(String),
}

impl Outcome {
    pub fn word(&self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Unknown(_) => "unknown",
            Self::Failed(_) => "failed",
            Self::NotSent(_) => "not_sent",
        }
    }

    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Sent => None,
            Self::Unknown(m) | Self::Failed(m) | Self::NotSent(m) => Some(m),
        }
    }
}

/// A write, planned and maybe sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// `owner/name#n`.
    pub issue: String,
    pub issue_id: IssueId,
    pub repo_private: bool,
    /// The transfer's target is private; `None` for other writes.
    pub to_private: Option<bool>,
    /// The issue's `updatedAt` when the write was planned.
    pub updated_at: String,
    pub state: IssueState,
    pub planned: Planned,
    pub plan_id: String,
    /// The last time a command sent this same write (#1021).
    pub sent_before: Option<Before>,
    /// Each step with its outcome; `None`: a dry run.
    pub outcomes: Vec<Option<Outcome>>,
    /// The code of the failure that stopped the steps after one was sent:
    /// it sets the exit status.
    pub stopped: Option<crate::ErrorCode>,
    /// After a sent transfer: where the issue lives now, as the read
    /// after it says (`owner/name#n`); `None`: not read, or not moved.
    pub moved_to: Option<String>,
}

impl Report {
    /// Whether `--confirm` sent it (a dry run did not).
    pub fn confirmed(&self) -> bool {
        self.outcomes.iter().any(Option::is_some)
    }

    /// 6 for a dry run; with `--confirm`: 0 when every step was sent, the
    /// stopping failure's status, else 1 (an answer was lost).
    pub fn exit_status(&self) -> u8 {
        if !self.confirmed() {
            return crate::ErrorCode::RefusedWrite.exit_status();
        }
        if let Some(code) = self.stopped {
            return code.exit_status();
        }
        u8::from(
            self.outcomes
                .iter()
                .any(|o| !matches!(o, Some(Outcome::Sent))),
        )
    }
}

/// `owner/name` and number of an issue reference, given an issue's own
/// repo for a bare `#123` or `123`.
fn duplicate_ref(text: &str, own: &str) -> Result<(String, u64)> {
    let bare = text.trim().trim_start_matches('#');
    if !bare.is_empty() && bare.bytes().all(|b| b.is_ascii_digit()) {
        let n = bare
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| Error::Usage(format!("`{}` is not an issue number", text.trim())))?;
        return Ok((own.to_owned(), n));
    }
    match IssueTarget::parse(text)? {
        IssueTarget::Ref {
            full_name, number, ..
        } => Ok((full_name, number)),
        IssueTarget::Id(_) => Err(Error::Usage(
            "--duplicate-of takes owner/repo#123, #123 or an issue URL".into(),
        )),
    }
}

/// The host's questions for `req` on issue `full_name#number`. A bad
/// argument is a usage error before anything is read.
pub fn ask(full_name: &str, number: u64, req: &Request) -> Result<Ask> {
    let kind = req
        .kind
        .ok_or_else(|| Error::Internal("an issue write without its kind".into()))?;
    let lower = |list: &[String]| -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        for item in list {
            let item = item.trim();
            if !item.is_empty() && !seen.iter().any(|s| s.eq_ignore_ascii_case(item)) {
                seen.push(item.to_owned());
            }
        }
        seen
    };
    let (add, remove) = (lower(&req.add), lower(&req.remove));
    if let Some(both) = add
        .iter()
        .find(|a| remove.iter().any(|r| r.eq_ignore_ascii_case(a)))
    {
        return Err(refused(format!(
            "`{}` is both added and removed",
            crate::text::clean(both)
        )));
    }
    let mut out = Ask {
        full_name: full_name.to_owned(),
        number,
        labels: Vec::new(),
        logins: Vec::new(),
        duplicate_of: None,
        transfer_to: None,
        issue_type: None,
    };
    match kind {
        Kind::Label | Kind::Assign if add.is_empty() && remove.is_empty() => {
            return Err(Error::Usage(format!(
                "`{}` needs --add or --remove",
                kind.command()
            )));
        }
        Kind::Label => out.labels = add.into_iter().chain(remove).collect(),
        Kind::Assign => {
            // Only people to add are looked up; one to remove must be an
            // assignee already.
            out.logins = add;
        }
        Kind::Close => {
            if let Some(dup) = &req.duplicate_of {
                if !matches!(req.reason, None | Some(CloseReason::Duplicate)) {
                    return Err(Error::Usage(
                        "--duplicate-of goes with --reason duplicate".into(),
                    ));
                }
                let (name, n) = duplicate_ref(dup, full_name)?;
                if name.eq_ignore_ascii_case(full_name) && n == number {
                    return Err(Error::Usage(
                        "an issue cannot be a duplicate of itself; nothing was sent".into(),
                    ));
                }
                out.duplicate_of = Some((name, n));
            } else if req.reason == Some(CloseReason::Duplicate) {
                return Err(Error::Usage(
                    "--reason duplicate needs --duplicate-of <ISSUE>".into(),
                ));
            }
        }
        Kind::Transfer => {
            let to = req
                .to
                .as_deref()
                .ok_or_else(|| Error::Usage("`issue transfer` needs the repo to move to".into()))?;
            if !crate::grammar::is_repo_name(to) {
                return Err(Error::Usage("a repo is owner/name, such as cli/cli".into()));
            }
            if to.eq_ignore_ascii_case(full_name) {
                return Err(refused(format!(
                    "the issue is in {} already",
                    crate::text::clean(full_name)
                )));
            }
            out.transfer_to = Some(to.to_owned());
        }
        Kind::Comment | Kind::Reopen => {}
    }
    Ok(out)
}

fn refused(why: String) -> Error {
    Error::WriteRefused(format!("{why}; nothing was sent"))
}

/// A permission that can triage (label, assign, close another's issue).
/// `MODERATE` (GitHub, 2026-11-12) ranks between `TRIAGE` and `WRITE`;
/// `TRIAGE_PLUS` is its deprecated name.
fn can_triage(permission: Option<&str>) -> Option<bool> {
    permission.map(|p| {
        matches!(
            p,
            "TRIAGE" | "MODERATE" | "TRIAGE_PLUS" | "WRITE" | "MAINTAIN" | "ADMIN"
        )
    })
}

/// A permission that can move an issue out of or into a repo. GitHub's
/// docs ("Transferring an issue to another repository", github/docs
/// b91c94a6fa, 2026-11-12): "To transfer an open issue to another
/// repository, you must have at least moderate access to the repository
/// the issue is in and the repository you're transferring the issue
/// to." Before the Moderate role (and on GitHub Enterprise Server, which
/// has none) the same sentence said "write access".
fn can_transfer(permission: Option<&str>) -> Option<bool> {
    permission.map(|p| {
        matches!(
            p,
            "MODERATE" | "TRIAGE_PLUS" | "WRITE" | "MAINTAIN" | "ADMIN"
        )
    })
}

/// A permission as words: GitHub's value in lower case, cleaned.
fn permission_word(permission: Option<&str>) -> String {
    crate::text::clean(permission.unwrap_or("none")).to_ascii_lowercase()
}

/// The issue's ref, `owner/name#n`.
fn issue_ref(ctx: &Context) -> String {
    format!(
        "{}#{}",
        crate::text::clean(&ctx.repo.full_name),
        ctx.issue.number
    )
}

/// The write `req` names on the issue as `ctx` read it, or why it cannot
/// go ahead. Nothing is sent. A refusal is a usage error: the command
/// asks for something the issue does not allow now.
pub fn build(req: &Request, ctx: &Context) -> Result<Planned> {
    use crate::text::clean;
    let kind = req
        .kind
        .ok_or_else(|| Error::Internal("an issue write without its kind".into()))?;
    let at = issue_ref(ctx);
    let mut lines = Vec::new();
    let mut skipped = Vec::new();
    let mut steps = Vec::new();
    let mut body = None;
    let mut spaces_replaced = 0;
    if kind != Kind::Comment && req.body.is_some() {
        return Err(Error::Usage(format!("`{}` takes no text", kind.command())));
    }
    // Every write needs the issues of a repo that takes writes.
    if ctx.repo.archived {
        return Err(refused(format!(
            "{} is archived: GitHub takes no writes there",
            clean(&ctx.repo.full_name)
        )));
    }
    if !ctx.repo.has_issues {
        return Err(refused(format!(
            "{} has issues turned off",
            clean(&ctx.repo.full_name)
        )));
    }
    let weak = can_triage(ctx.repo.viewer_permission.as_deref()) == Some(false);
    let state = |s: IssueState| match s {
        IssueState::Open => "open",
        IssueState::Closed => "closed",
    };
    match kind {
        Kind::Comment => {
            let text = req.body.as_deref().ok_or_else(|| {
                Error::Usage(
                    "`issue comment` needs a text: --body TEXT or --body-file PATH (- reads stdin)"
                        .into(),
                )
            })?;
            let checked = crate::review::check_body(text).map_err(refused)?;
            lines.push(format!("comment on {at}"));
            if ctx.issue.locked {
                lines.push("the issue is locked: only people with write access can comment".into());
            }
            spaces_replaced = checked.spaces_replaced;
            body = Some(checked.text.clone());
            steps.push(Step::Comment { body: checked.text });
        }
        Kind::Label => {
            let found = |name: &str| -> Result<Named> {
                ctx.labels
                    .iter()
                    .find(|(asked, _)| asked.eq_ignore_ascii_case(name))
                    .and_then(|(_, l)| l.clone())
                    .ok_or_else(|| {
                        refused(format!(
                            "{} has no label `{}`",
                            clean(&ctx.repo.full_name),
                            clean(name)
                        ))
                    })
            };
            let complete = ctx.issue.labels_total <= ctx.issue.labels.len() as u64;
            let has = |l: &Named| ctx.issue.labels.iter().any(|x| x.id == l.id);
            let (mut add, mut remove) = (Vec::new(), Vec::new());
            for name in dedup(&req.add) {
                let l = found(&name)?;
                if has(&l) {
                    skipped.push(format!("{at} has the label `{}` already", clean(&l.name)));
                } else {
                    add.push(l);
                }
            }
            for name in dedup(&req.remove) {
                let l = found(&name)?;
                if complete && !has(&l) {
                    skipped.push(format!("{at} does not have the label `{}`", clean(&l.name)));
                } else {
                    remove.push(l);
                }
            }
            if add.is_empty() && remove.is_empty() {
                return Err(refused(format!(
                    "nothing to change: {}",
                    skipped.join("; ")
                )));
            }
            let names = |l: &[Named]| {
                l.iter()
                    .map(|n| format!("`{}`", clean(&n.name)))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            if !add.is_empty() {
                lines.push(format!("add the labels {} to {at}", names(&add)));
                steps.push(Step::AddLabels(add));
            }
            if !remove.is_empty() {
                lines.push(format!("remove the labels {} from {at}", names(&remove)));
                steps.push(Step::RemoveLabels(remove));
            }
            if weak {
                lines.push(weak_line(ctx));
            }
        }
        Kind::Assign => {
            let assigned = |login: &str| {
                ctx.issue
                    .assignees
                    .iter()
                    .find(|a| a.name.eq_ignore_ascii_case(login))
            };
            let (mut add, mut remove) = (Vec::new(), Vec::new());
            for login in dedup(&req.add) {
                if let Some(a) = assigned(&login) {
                    skipped.push(format!("{} is assigned to {at} already", clean(&a.name)));
                    continue;
                }
                let user = ctx
                    .users
                    .iter()
                    .find(|(asked, _)| asked.eq_ignore_ascii_case(&login))
                    .and_then(|(_, u)| u.clone())
                    .filter(|u| u.name.eq_ignore_ascii_case(&login))
                    .ok_or_else(|| {
                        if ctx.users_cut.iter().any(|c| c.eq_ignore_ascii_case(&login)) {
                            return refused(format!(
                                "gic cannot tell whether {} can be assigned: GitHub lists more \
                                 than 100 people of {} for that name, and not that login among \
                                 the first",
                                clean(&login),
                                clean(&ctx.repo.full_name)
                            ));
                        }
                        refused(format!(
                            "{} cannot be assigned here: GitHub does not list them among the \
                             people {} can assign",
                            clean(&login),
                            clean(&ctx.repo.full_name)
                        ))
                    })?;
                add.push(user);
            }
            let complete = ctx.issue.assignees_total <= ctx.issue.assignees.len() as u64;
            for login in dedup(&req.remove) {
                match assigned(&login) {
                    Some(a) => remove.push(a.clone()),
                    None if complete => {
                        skipped.push(format!("{} is not assigned to {at}", clean(&login)));
                    }
                    None => {
                        return Err(refused(format!(
                            "gic read {} of the {} assignees of {at}, and {} is not among them",
                            ctx.issue.assignees.len(),
                            ctx.issue.assignees_total,
                            clean(&login)
                        )));
                    }
                }
            }
            if add.is_empty() && remove.is_empty() {
                return Err(refused(format!(
                    "nothing to change: {}",
                    skipped.join("; ")
                )));
            }
            let names = |l: &[Named]| {
                l.iter()
                    .map(|n| clean(&n.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            if !add.is_empty() {
                lines.push(format!("assign {} to {at}", names(&add)));
                steps.push(Step::AddAssignees(add));
            }
            if !remove.is_empty() {
                lines.push(format!("unassign {} from {at}", names(&remove)));
                steps.push(Step::RemoveAssignees(remove));
            }
            if weak {
                lines.push(weak_line(ctx));
            }
        }
        Kind::Close => {
            if ctx.issue.state == IssueState::Closed {
                return Err(refused(format!("{at} is closed already")));
            }
            let reason = match (&req.reason, &ctx.duplicate) {
                (Some(r), _) => *r,
                (None, Some(_)) => CloseReason::Duplicate,
                (None, None) => CloseReason::Completed,
            };
            let duplicate = match &ctx.duplicate {
                None => None,
                Some(None) => {
                    return Err(refused(
                        "--duplicate-of names no issue that GitHub shows this token (a pull \
                         request cannot be one)"
                            .into(),
                    ));
                }
                Some(Some(d)) if d.node_id == ctx.issue.node_id => {
                    return Err(refused("an issue cannot be a duplicate of itself".into()));
                }
                Some(Some(d)) => Some(d.clone()),
            };
            lines.push(match &duplicate {
                Some(d) => format!(
                    "close {at} as a duplicate of {}#{}",
                    clean(&d.full_name),
                    d.number
                ),
                None => format!(
                    "close {at} as {}",
                    match reason {
                        CloseReason::Completed => "completed",
                        CloseReason::NotPlanned => "not planned",
                        CloseReason::Duplicate => "a duplicate",
                    }
                ),
            });
            steps.push(Step::Close { reason, duplicate });
        }
        Kind::Reopen => {
            if ctx.issue.state == IssueState::Open {
                return Err(refused(format!("{at} is open already")));
            }
            lines.push(format!("reopen {at}"));
            steps.push(Step::Reopen);
        }
        Kind::Transfer => {
            let to = match &ctx.target {
                Some(Some(to)) => to.clone(),
                _ => {
                    return Err(refused(format!(
                        "GitHub has no repo {} that this token can see",
                        clean(req.to.as_deref().unwrap_or_default())
                    )));
                }
            };
            let target = clean(&to.full_name);
            // The docs (see `can_transfer`) cover open issues only.
            if ctx.issue.state == IssueState::Closed {
                return Err(refused(format!(
                    "{at} is closed: GitHub documents moving open issues only; reopen it \
                     first"
                )));
            }
            if can_transfer(ctx.repo.viewer_permission.as_deref()) == Some(false) {
                return Err(refused(format!(
                    "moving an issue needs at least moderate access to {}; GitHub gives you \
                     {}",
                    clean(&ctx.repo.full_name),
                    permission_word(ctx.repo.viewer_permission.as_deref())
                )));
            }
            if to.db_id == ctx.repo.db_id {
                return Err(refused(format!("{at} is in {target} already")));
            }
            if !to.owner.eq_ignore_ascii_case(&ctx.repo.owner) {
                return Err(refused(format!(
                    "GitHub moves an issue only between repos of one owner: {} is not {}",
                    clean(&to.owner),
                    clean(&ctx.repo.owner)
                )));
            }
            if ctx.repo.is_private && !to.is_private {
                return Err(refused(format!(
                    "GitHub does not move an issue from a private repo to a public one \
                     ({target})"
                )));
            }
            if !to.has_issues {
                return Err(refused(format!("{target} has issues turned off")));
            }
            if to.archived {
                return Err(refused(format!("{target} is archived")));
            }
            if can_transfer(to.viewer_permission.as_deref()) == Some(false) {
                return Err(refused(format!(
                    "moving an issue needs at least moderate access to {target}; GitHub \
                     gives you {}",
                    permission_word(to.viewer_permission.as_deref())
                )));
            }
            // What GitHub keeps, by its docs (see `can_transfer`): "comments
            // and assignees are retained. Labels and milestones are also
            // retained if they're present in the target repository, with
            // labels matching by name and milestones matching by both name
            // and due date." "The original URL redirects to the new issue's
            // URL." Someone who cannot read the target gets no issue there
            // (review of #603).
            lines.push(format!("MOVE {at} to {target}"));
            lines.push(format!(
                "the issue leaves {}: it gets a new number in {target}, and its old URL \
                 redirects there for people who can read {target}",
                clean(&ctx.repo.full_name)
            ));
            lines.push(format!(
                "comments and assignees move with it; labels move only where {target} has \
                 one of the same name, milestones only where it has one of the same name \
                 and due date"
            ));
            if ctx.repo.is_private {
                lines.push(format!("readers of {target} can read it"));
            }
            if !ctx.repo.is_private && to.is_private {
                lines.push(format!(
                    "{target} is private: people who could read the issue may not read it \
                     there"
                ));
            }
            steps.push(Step::Transfer { to });
        }
    }
    lines.push(format!(
        "as {} · the issue is {}, updated {}",
        clean(&ctx.viewer),
        state(ctx.issue.state),
        clean(&ctx.issue.updated_at)
    ));
    if spaces_replaced > 0 {
        lines.push(if spaces_replaced == 1 {
            "1 odd space became a plain space".into()
        } else {
            format!("{spaces_replaced} odd spaces became plain spaces")
        });
    }
    Ok(Planned {
        kind,
        steps,
        lines,
        skipped,
        body,
        spaces_replaced,
    })
}

fn weak_line(ctx: &Context) -> String {
    format!(
        "your permission on {} is {}: GitHub refuses this write unless you can triage",
        crate::text::clean(&ctx.repo.full_name),
        permission_word(ctx.repo.viewer_permission.as_deref())
    )
}

/// Names or logins without blanks and repeats (any case).
fn dedup(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in list {
        let item = item.trim();
        if !item.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(item)) {
            out.push(item.to_owned());
        }
    }
    out
}

/// The plan ID: `i1.<issue>.<write>`, two hashes. The first is of the
/// issue as read (its update time, state, labels and assignees), the
/// second of the account and what the write sends. A mismatch says which
/// part moved.
pub fn plan_id(account: &AccountId, ctx: &Context, planned: &Planned) -> String {
    let sorted = |list: &[Named]| {
        let mut ids: Vec<&str> = list.iter().map(|n| n.id.as_str()).collect();
        ids.sort_unstable();
        ids.join(",")
    };
    let issue = [
        ctx.issue.node_id.clone(),
        ctx.issue.updated_at.clone(),
        format!("{:?}", ctx.issue.state),
        ctx.issue.state_reason.clone().unwrap_or_default(),
        sorted(&ctx.issue.labels),
        ctx.issue.labels_total.to_string(),
        sorted(&ctx.issue.assignees),
        ctx.issue.assignees_total.to_string(),
    ];
    let mut write = vec![
        crate::plan::account(account),
        planned.kind.command().to_owned(),
        ctx.issue.node_id.clone(),
    ];
    write.extend(planned.steps.iter().map(Step::parts));
    fn refs(v: &[String]) -> Vec<&str> {
        v.iter().map(String::as_str).collect()
    }
    format!(
        "i1.{:016x}.{:016x}",
        crate::plan::fnv(&refs(&issue)),
        crate::plan::fnv(&refs(&write))
    )
}

/// The names gic remembers a sent write by. A comment is known by its
/// text too: it moves the issue's update time, and so its own plan.
fn key(account: &AccountId, ctx: &Context, planned: &Planned) -> sent_plans::Key {
    let text = planned.body.as_deref().map(|body| {
        sent_plans::text_key(&[
            &crate::plan::account(account),
            planned.kind.command(),
            &ctx.issue.node_id,
            body,
        ])
    });
    sent_plans::Key {
        plan: plan_id(account, ctx, planned),
        text,
    }
}

/// `Ok` when `given` is the plan the write would send now; else
/// `plan_stale`, saying whether the issue changed or the write did.
pub fn check(given: &str, now: &str) -> Result<()> {
    if given == now {
        return Ok(());
    }
    let issue = |id: &str| {
        id.strip_prefix("i1.")
            .and_then(|r| r.split('.').next())
            .map(str::to_owned)
    };
    let why = match (issue(given), issue(now)) {
        (None, _) => format!(
            "`{}` is not a plan ID of an issue write's dry run",
            crate::text::clean(given)
        ),
        (Some(a), Some(b)) if a != b => "the issue changed on GitHub since the dry run (a \
                                         comment, a label, an assignee or its state): read it \
                                         again and plan again"
            .into(),
        _ => "what the write would send changed since the dry run, or the dry run was as \
              another account"
            .into(),
    };
    Err(Error::PlanStale(format!("{why}; nothing was sent")))
}

/// The issue a command names: `owner/name` and number. A stable ID must
/// be in the cache, for its repo's name. An issue of another host is
/// refused with words the log never gets (#645).
pub async fn locate(cache: &Cache, target: &IssueTarget) -> Result<(String, u64)> {
    let host = &cache.account().host;
    match target {
        IssueTarget::Id(id) if id.host != *host => Err(Error::WriteRefused(format!(
            "{} is on another host than this account ({host})",
            crate::text::clean(&id.to_string())
        ))),
        IssueTarget::Id(id) => {
            let stored = cache.issue(id.clone()).await?.ok_or_else(|| {
                Error::not_cached("this issue is not in the local cache: name it as owner/repo#123")
            })?;
            Ok((stored.record.repo.full_name, id.number))
        }
        IssueTarget::Ref {
            host: Some(h),
            full_name,
            ..
        } if h != host => Err(Error::WriteRefused(format!(
            "{} is on {h}; this account is on {host}",
            crate::text::clean(full_name)
        ))),
        IssueTarget::Ref {
            full_name, number, ..
        } => Ok((full_name.clone(), *number)),
    }
}

/// Read the issue and what the write names, plan the write, and with
/// `confirm` send its steps once each, one at a time, if the plan is
/// still the dry run's. The issue is read again after a send, whatever
/// happened, so the cache shows it. `sent` holds the plans sent before:
/// none goes out twice (#1021), also while GitHub still shows the issue
/// as it was.
pub async fn run<P: Provider>(
    provider: &P,
    cache: &Cache,
    sent: &SentPlans,
    target: &IssueTarget,
    req: &Request,
    confirm: Option<&str>,
    clock: crate::session::Clock,
) -> Result<Report> {
    let (full_name, number) = locate(cache, target).await?;
    let ask = ask(&full_name, number, req)?;
    let ctx = provider.issue_write_context(&ask).await?;
    // A stable ID names a repo by its numeric ID: a renamed repo, or
    // another repo that took its old name, never gets the write.
    if let IssueTarget::Id(id) = target
        && (id.repo_db_id != ctx.repo.db_id || id.number != ctx.issue.number)
    {
        return Err(refused(format!(
            "{} is not {}#{} on GitHub now (the repo was renamed, or another repo has its \
             name)",
            crate::text::clean(&id.to_string()),
            crate::text::clean(&ctx.repo.full_name),
            ctx.issue.number
        )));
    }
    let mut planned = build(req, &ctx)?;
    let key = key(cache.account(), &ctx, &planned);
    let earlier = sent.before(&key).await?;
    let before = earlier.send();
    let plan_id = sent_plans::id(&key.plan, earlier.plan.as_ref());
    if let (Some(before), None) = (&before, confirm) {
        planned.lines.push(before.line(clock()));
    }
    let issue_id = IssueId {
        host: cache.account().host.clone(),
        repo_db_id: ctx.repo.db_id,
        number: ctx.issue.number,
    };
    let mut report = Report {
        issue: issue_ref(&ctx),
        issue_id: issue_id.clone(),
        repo_private: ctx.repo.is_private,
        to_private: planned.steps.iter().find_map(|s| match s {
            Step::Transfer { to } => Some(to.is_private),
            _ => None,
        }),
        updated_at: ctx.issue.updated_at.clone(),
        state: ctx.issue.state,
        outcomes: vec![None; planned.steps.len()],
        planned,
        plan_id,
        sent_before: before,
        stopped: None,
        moved_to: None,
    };
    let Some(given) = confirm else {
        return Ok(report);
    };
    let ticket = sent
        .begin(given, &key, earlier.plan, check, clock())
        .await?;
    let (outcomes, failed) = send_steps(
        provider,
        &ctx.issue.node_id,
        &report.planned.steps,
        report.planned.kind.command(),
    )
    .await;
    let known = if outcomes.iter().any(|o| matches!(o, Outcome::Unknown(_))) {
        Some(Known::Unknown)
    } else {
        outcomes
            .iter()
            .any(|o| matches!(o, Outcome::Sent))
            .then_some(Known::Sent)
    };
    sent.end(ticket, known).await;
    if let Some(e) = failed {
        // Nothing applied yet: the error is the command's.
        if matches!(outcomes.first(), Some(Outcome::Failed(_))) {
            tracing::info!(
                kind = report.planned.kind.command(),
                code = e.code().as_str(),
                "issue write refused"
            );
            reread(provider, cache, &ctx, &issue_id, clock).await;
            return Err(e);
        }
        if !e.may_have_applied() {
            report.stopped = Some(e.code());
        }
    }
    report.outcomes = outcomes.into_iter().map(Some).collect();
    report.moved_to = reread(provider, cache, &ctx, &issue_id, clock).await;
    Ok(report)
}

/// Send a write's steps on issue `node_id`, each once, one at a time
/// (ADR 0019): never a retry. A lost answer stops the rest (the step may
/// have happened); a refused step stops the rest too. Returns each
/// step's outcome and the error that stopped them, if one did. `what`:
/// the write's kind, for the log (never host text).
pub async fn send_steps<P: Provider>(
    provider: &P,
    node_id: &str,
    steps: &[Step],
    what: &str,
) -> (Vec<Outcome>, Option<Error>) {
    let mut out = Vec::with_capacity(steps.len());
    let mut stop: Option<String> = None;
    let mut failed = None;
    for step in steps {
        let outcome = match &stop {
            Some(why) => Outcome::NotSent(why.clone()),
            None => match provider.issue_write(node_id, step).await {
                Ok(()) => Outcome::Sent,
                Err(e) if e.may_have_applied() => {
                    stop = Some("not sent: the answer to the step before was lost".into());
                    let o = Outcome::Unknown(format!(
                        "the answer was lost ({e}); the step may have happened: read the \
                         issue before you try again"
                    ));
                    failed = Some(e);
                    o
                }
                Err(e) => {
                    stop = Some(format!("not sent after a failed step: {e}"));
                    let o = Outcome::Failed(e.to_string());
                    failed = Some(e);
                    o
                }
            },
        };
        // The kind only: a failure's text is the host's (ADR 0008).
        tracing::info!(
            kind = what,
            step = step.mutation(),
            outcome = outcome.word(),
            "issue write step"
        );
        out.push(outcome);
    }
    (out, failed)
}

/// The steps of a Triage tab write that the CLI's kinds do not have
/// (NEX-424): set the type, hide comments, lock or unlock. Each with
/// what it does in words. Refused as `build` refuses: nothing is sent.
pub fn plan_triage(
    write: &crate::triage::Write,
    ctx: &Context,
) -> Result<(Vec<Step>, Vec<String>)> {
    use crate::text::clean;
    use crate::triage::Write;
    let at = issue_ref(ctx);
    let can = can_triage(ctx.repo.viewer_permission.as_deref());
    if can == Some(false) {
        return Err(refused(format!(
            "your permission on {} is {}: GitHub refuses this write unless you can triage",
            clean(&ctx.repo.full_name),
            permission_word(ctx.repo.viewer_permission.as_deref())
        )));
    }
    Ok(match write {
        Write::SetType { name } => match &ctx.issue_type {
            Some(Some(t)) => (
                vec![Step::SetType(t.clone())],
                vec![format!("set the type of {at} to {}", clean(&t.name))],
            ),
            _ => {
                return Err(refused(format!(
                    "{} has no issue type `{}`",
                    clean(&ctx.repo.full_name),
                    clean(name)
                )));
            }
        },
        Write::Minimize { comments, why } => (
            comments
                .iter()
                .map(|c| Step::Minimize {
                    comment: c.clone(),
                    classifier: *why,
                })
                .collect(),
            comments
                .iter()
                .map(|_| format!("hide a comment of the reporter on {at} {}", why.words()))
                .collect(),
        ),
        Write::Lock if ctx.issue.locked => {
            return Err(refused(format!("{at} is locked already")));
        }
        Write::Lock => (vec![Step::Lock], vec![format!("lock {at} as spam")]),
        Write::Unlock if !ctx.issue.locked => {
            return Err(refused(format!("{at} is not locked")));
        }
        Write::Unlock => (vec![Step::Unlock], vec![format!("unlock {at}")]),
        _ => {
            return Err(Error::Internal(
                "a triage write the CLI's kinds plan".into(),
            ));
        }
    })
}

/// Read the issue again after a write and store it; a failed read keeps
/// the old rows. Returns where the issue lives when it is not where it
/// was (a transfer).
async fn reread<P: Provider>(
    provider: &P,
    cache: &Cache,
    ctx: &Context,
    asked: &IssueId,
    clock: crate::session::Clock,
) -> Option<String> {
    let started = clock();
    let detail = match provider.issue_detail(&ctx.issue.node_id).await {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(error = %e.log_text(), "reading the issue after a write failed");
            return None;
        }
    };
    let i = &detail.issue;
    let moved = (i.repo.db_id != ctx.repo.db_id || i.number != ctx.issue.number)
        .then(|| format!("{}#{}", crate::text::clean(&i.repo.full_name), i.number));
    if let Err(e) = cache
        .record_issue_detail(started, detail, Some(asked.clone()))
        .await
    {
        tracing::warn!(error = %e.log_text(), "storing the issue after a write failed");
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(name: &str, private: bool) -> RepoFacts {
        RepoFacts {
            db_id: if name == "o/r" { 1 } else { 2 },
            node_id: format!("R_{name}"),
            full_name: name.into(),
            owner: name.split('/').next().unwrap().into(),
            is_private: private,
            viewer_permission: Some("WRITE".into()),
            has_issues: true,
            archived: false,
        }
    }

    fn named(id: &str, name: &str) -> Named {
        Named {
            id: id.into(),
            name: name.into(),
        }
    }

    fn ctx() -> Context {
        Context {
            viewer: "mona".into(),
            repo: repo("o/r", false),
            issue: IssueFacts {
                node_id: "I_7".into(),
                number: 7,
                state: IssueState::Open,
                state_reason: None,
                updated_at: "2026-11-16T10:00:00Z".into(),
                locked: false,
                labels: vec![named("LA_bug", "bug")],
                labels_total: 1,
                assignees: vec![named("U_1", "hubot")],
                assignees_total: 1,
            },
            labels: vec![
                ("bug".into(), Some(named("LA_bug", "bug"))),
                ("Docs".into(), Some(named("LA_docs", "docs"))),
                ("nope".into(), None),
            ],
            users: vec![("mona".into(), Some(named("U_2", "mona")))],
            users_cut: Vec::new(),
            duplicate: None,
            target: None,
            issue_type: None,
        }
    }

    fn req(kind: Kind) -> Request {
        Request {
            kind: Some(kind),
            ..Request::default()
        }
    }

    fn account(host: &str, user_db_id: u64) -> AccountId {
        AccountId {
            host: gic_proto::Host::parse(host).unwrap(),
            user_db_id,
        }
    }

    /// #1021: a comment moves the issue's update time, so its next dry
    /// run has another plan. gic still knows it by its text.
    #[test]
    fn a_comment_is_known_by_its_text_after_the_issue_moved() {
        let me = account("github.com", 7);
        let key_of = |ctx: &Context, kind, body: Option<&str>| {
            let req = Request {
                body: body.map(str::to_owned),
                ..req(kind)
            };
            key(&me, ctx, &build(&req, ctx).unwrap())
        };
        let mut later = ctx();
        later.issue.updated_at = "2026-11-16T11:00:00Z".into();
        let first = key_of(&ctx(), Kind::Comment, Some("hi"));
        let again = key_of(&later, Kind::Comment, Some("hi"));
        assert_ne!(first.plan, again.plan);
        assert!(first.text.is_some() && first.text == again.text);
        let other = key_of(&ctx(), Kind::Comment, Some("ho"));
        assert_ne!(first.text, other.text);
        // A second close posts nothing twice.
        assert_eq!(key_of(&ctx(), Kind::Close, None).text, None);
    }

    fn plan_of(ctx: &Context, planned: &Planned) -> String {
        plan_id(&account("github.com", 7), ctx, planned)
    }

    /// #645: a dry run as one account is no plan of another, and the
    /// error does not say that the issue changed.
    #[test]
    fn the_plan_id_names_the_account() {
        let c = ctx();
        let r = Request {
            add: vec!["docs".into()],
            ..req(Kind::Label)
        };
        let planned = build(&r, &c).unwrap();
        let mine = plan_of(&c, &planned);
        for other in [account("github.com", 8), account("ghe.corp", 7)] {
            let err = check(&mine, &plan_id(&other, &c, &planned)).unwrap_err();
            assert_eq!(err.code(), crate::ErrorCode::PlanStale);
            assert!(err.to_string().contains("another account"), "{err}");
            assert!(!err.to_string().contains("issue changed"), "{err}");
        }
    }

    /// The plan ID names the issue as read and what the write sends: a
    /// new comment on the issue (its update time) makes the plan stale,
    /// and the error says the issue changed.
    #[test]
    fn a_plan_is_stale_when_the_issue_changed() {
        let r = Request {
            add: vec!["docs".into()],
            ..req(Kind::Label)
        };
        let c = ctx();
        let id = plan_of(&c, &build(&r, &c).unwrap());
        assert!(id.starts_with("i1."), "{id}");
        assert_eq!(id, plan_of(&c, &build(&r, &c).unwrap()), "stable");
        let mut later = ctx();
        later.issue.updated_at = "2026-11-16T10:05:00Z".into();
        let now = plan_of(&later, &build(&r, &later).unwrap());
        let err = check(&id, &now).unwrap_err();
        assert_eq!(err.code(), crate::ErrorCode::PlanStale);
        assert!(err.to_string().contains("issue changed"), "{err}");
        let other = Request {
            add: vec!["docs".into()],
            remove: vec!["bug".into()],
            ..req(Kind::Label)
        };
        let err = check(&id, &plan_of(&c, &build(&other, &c).unwrap())).unwrap_err();
        assert!(err.to_string().contains("would send changed"), "{err}");
        let err = check("p1.abc.0123", &id).unwrap_err();
        assert!(err.to_string().contains("not a plan ID"), "{err}");
    }

    /// Labels: a label the issue has is skipped, a label the repo lacks
    /// is refused, and nothing left to change is refused.
    #[test]
    fn labels_add_and_remove_what_changes() {
        let c = ctx();
        let r = Request {
            add: vec!["bug".into(), "Docs".into()],
            ..req(Kind::Label)
        };
        let p = build(&r, &c).unwrap();
        assert_eq!(
            p.steps,
            vec![Step::AddLabels(vec![named("LA_docs", "docs")])]
        );
        assert_eq!(p.skipped, ["o/r#7 has the label `bug` already"]);
        let r = Request {
            add: vec!["nope".into()],
            ..req(Kind::Label)
        };
        let err = build(&r, &c).unwrap_err().to_string();
        assert!(err.contains("has no label `nope`"), "{err}");
        let r = Request {
            add: vec!["bug".into()],
            ..req(Kind::Label)
        };
        let err = build(&r, &c).unwrap_err().to_string();
        assert!(err.starts_with("nothing to change"), "{err}");
        assert!(
            ask("o/r", 7, &req(Kind::Label)).is_err(),
            "needs --add or --remove"
        );
        let both = Request {
            add: vec!["bug".into()],
            remove: vec!["BUG".into()],
            ..req(Kind::Label)
        };
        assert!(ask("o/r", 7, &both).is_err());
    }

    /// Assign: only people the repo can assign; a person to remove must
    /// be assigned.
    #[test]
    fn assignees_must_be_assignable() {
        let c = ctx();
        let r = Request {
            add: vec!["mona".into()],
            remove: vec!["hubot".into()],
            ..req(Kind::Assign)
        };
        let p = build(&r, &c).unwrap();
        assert_eq!(
            p.steps,
            vec![
                Step::AddAssignees(vec![named("U_2", "mona")]),
                Step::RemoveAssignees(vec![named("U_1", "hubot")])
            ]
        );
        let r = Request {
            add: vec!["octocat".into()],
            ..req(Kind::Assign)
        };
        let err = build(&r, &c).unwrap_err().to_string();
        assert!(err.contains("cannot be assigned here"), "{err}");
        // GitHub's list of matches was cut: not known, not refused as
        // not assignable.
        let mut cut = ctx();
        cut.users.push(("octocat".into(), None));
        cut.users_cut.push("octocat".into());
        let err = build(&r, &cut).unwrap_err().to_string();
        assert!(err.contains("cannot tell whether octocat"), "{err}");
    }

    /// No write goes to an archived repo, or to one with issues off.
    #[test]
    fn an_archived_repo_or_issues_off_takes_no_write() {
        let mut c = ctx();
        let r = Request {
            body: Some("hi".into()),
            ..req(Kind::Comment)
        };
        assert!(build(&r, &c).is_ok());
        c.repo.archived = true;
        let err = build(&r, &c).unwrap_err().to_string();
        assert!(err.contains("archived"), "{err}");
        c.repo.archived = false;
        c.repo.has_issues = false;
        let err = build(&r, &c).unwrap_err().to_string();
        assert!(err.contains("issues turned off"), "{err}");
    }

    /// Close and reopen refuse what is so already; a duplicate names the
    /// issue it closes in favour of.
    #[test]
    fn close_reopen_and_duplicate() {
        let mut c = ctx();
        let p = build(&req(Kind::Close), &c).unwrap();
        assert_eq!(
            p.steps,
            vec![Step::Close {
                reason: CloseReason::Completed,
                duplicate: None
            }]
        );
        assert!(build(&req(Kind::Reopen), &c).is_err());
        c.duplicate = Some(Some(DuplicateFacts {
            node_id: "I_3".into(),
            full_name: "o/r".into(),
            number: 3,
        }));
        let r = Request {
            duplicate_of: Some("#3".into()),
            ..req(Kind::Close)
        };
        assert_eq!(
            ask("o/r", 7, &r).unwrap().duplicate_of,
            Some(("o/r".into(), 3))
        );
        let p = build(&r, &c).unwrap();
        assert_eq!(p.lines[0], "close o/r#7 as a duplicate of o/r#3");
        let bad = Request {
            duplicate_of: Some("#3".into()),
            reason: Some(CloseReason::NotPlanned),
            ..req(Kind::Close)
        };
        assert!(ask("o/r", 7, &bad).is_err());
        let own = Request {
            duplicate_of: Some("o/r#7".into()),
            ..req(Kind::Close)
        };
        assert!(ask("o/r", 7, &own).is_err());
        c.issue.state = IssueState::Closed;
        assert!(build(&req(Kind::Close), &c).is_err());
        assert!(build(&req(Kind::Reopen), &c).is_ok());
    }

    /// A transfer says plainly that the issue moves, and is refused
    /// where GitHub would refuse it.
    #[test]
    fn a_transfer_says_that_the_issue_moves() {
        let mut c = ctx();
        let r = Request {
            to: Some("o/other".into()),
            ..req(Kind::Transfer)
        };
        assert!(ask("o/r", 7, &r).is_ok());
        c.target = Some(Some(repo("o/other", false)));
        let p = build(&r, &c).unwrap();
        assert_eq!(p.lines[0], "MOVE o/r#7 to o/other");
        assert!(p.lines[1].contains("new number"), "{:?}", p.lines);
        let mut other_owner = repo("x/other", false);
        other_owner.db_id = 9;
        c.target = Some(Some(other_owner));
        assert!(build(&r, &c).unwrap_err().to_string().contains("one owner"));
        c.repo.is_private = true;
        c.target = Some(Some(repo("o/other", false)));
        assert!(build(&r, &c).unwrap_err().to_string().contains("private"));
        c.repo.is_private = false;
        let mut read_only = repo("o/other", false);
        read_only.viewer_permission = Some("READ".into());
        c.target = Some(Some(read_only));
        let err = build(&r, &c).unwrap_err().to_string();
        assert!(err.contains("moderate access to o/other"), "{err}");
        // Moderate access to both repos is enough (GitHub, 2026-11-12).
        let mut moderate = repo("o/other", false);
        moderate.viewer_permission = Some("MODERATE".into());
        c.target = Some(Some(moderate));
        c.repo.viewer_permission = Some("MODERATE".into());
        assert!(build(&r, &c).is_ok());
        // The source repo needs it too, and the issue must be open.
        c.repo.viewer_permission = Some("TRIAGE".into());
        let err = build(&r, &c).unwrap_err().to_string();
        assert!(err.contains("moderate access to o/r;"), "{err}");
        c.repo.viewer_permission = Some("WRITE".into());
        c.issue.state = IssueState::Closed;
        let err = build(&r, &c).unwrap_err().to_string();
        assert!(err.contains("is closed"), "{err}");
        c.issue.state = IssueState::Open;
        // From a private repo: the plan says who can read it then.
        c.repo.is_private = true;
        c.target = Some(Some(repo("o/other", true)));
        let p = build(&r, &c).unwrap();
        let line = "readers of o/other can read it".to_owned();
        assert!(p.lines.contains(&line), "{:?}", p.lines);
        c.repo.is_private = false;
        c.target = Some(None);
        assert!(build(&r, &c).unwrap_err().to_string().contains("no repo"));
        let same = Request {
            to: Some("O/R".into()),
            ..req(Kind::Transfer)
        };
        assert!(ask("o/r", 7, &same).is_err());
    }
}
