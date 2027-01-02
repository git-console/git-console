//! Checked on this commit (#672, doc 68 bet 3): what the host says was
//! checked on the PR's head, and what was not. Each reviewer's latest
//! review and the commit it was on, with what came since; approvals by
//! people apart from bots and from accounts without write access; the
//! required checks that ran, never reported, failed and then passed when
//! run again, or whose run ran again; test files; code owners; the base.
//!
//! Facts only: no score, no "safe", no ranking of people. A fact gic did
//! not read is `NotKnown` with its reason, never empty and never a guess.
//! A list GitHub cut says so. Every fact is for the row's head: a read for
//! another head says nothing for this one. The reviews also need a read
//! at or after the PR's last update: an older one can miss a review.
//!
//! `of` is a pure function; the cache read calls it, off the UI loop, with
//! the stored commit list (`xray`) and CODEOWNERS (`xray path`).

use std::collections::{BTreeMap, HashSet};

use gic_proto::AuthorKind;

use crate::cache::{PrDetailView, PrSummary, PrView, ReviewRecord};
use crate::checks::{Outcome, newest, outcome};
use crate::xray::codeowners::Steps;

/// What the host says was checked on the head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// The head the facts are for: the row's, when the read was made.
    /// `None`: not known, and then no fact is.
    pub head: Option<String>,
    pub reviews: Fact<Reviews>,
    pub checks: Fact<Checks>,
    pub tests: Fact<Tests>,
    pub owners: Fact<Owners>,
    pub base: Fact<Base>,
}

/// A fact, or why gic does not know it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fact<T> {
    Known(T),
    NotKnown(Why),
}

impl<T> Fact<T> {
    pub fn known(&self) -> Option<&T> {
        match self {
            Self::Known(t) => Some(t),
            Self::NotKnown(_) => None,
        }
    }
}

/// Why a fact is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// No detail read, or the head is not known.
    NotRead,
    /// The stored read is for another head than the row's.
    OldRead,
    /// GitHub cut a list the fact needs.
    Cut,
    /// The detail was read before the PR's last update: a newer review
    /// can be missing (`:next`, #672; the PR view's reviews, #856).
    BeforeUpdate,
    /// An approver of the head has an account type gic does not know.
    KindNotKnown,
    /// The base's rules were not read whole.
    RulesNotRead,
    /// The PR's file list is not read for its head.
    FilesNotRead,
    /// No CODEOWNERS read is stored for the repo (`xray path` reads it).
    OwnersNotRead,
    /// The stored CODEOWNERS is of another branch than the PR's base.
    OwnersOtherBranch,
    /// The CODEOWNERS file is too large or binary, or it has too many
    /// rules for the PR's files (`OWNER_STEPS`).
    OwnersUnreadable,
    /// The CODEOWNERS file has lines gic cannot take: GitHub may read
    /// them another way.
    OwnersSkipped,
    /// The read did not ask GitHub which CODEOWNERS lines have errors.
    OwnersErrorsNotRead,
    /// What landed on the base is not read for the head and base.
    BaseNotRead,
    /// The PR is not open: its base no longer moves under it.
    NotOpen,
}

impl Why {
    /// The stable code of the records.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotRead => "not_read",
            Self::OldRead => "old_read",
            Self::Cut => "cut",
            Self::BeforeUpdate => "before_update",
            Self::KindNotKnown => "kind_not_known",
            Self::RulesNotRead => "rules_not_read",
            Self::FilesNotRead => "files_not_read",
            Self::OwnersNotRead => "owners_not_read",
            Self::OwnersOtherBranch => "owners_other_branch",
            Self::OwnersUnreadable => "owners_unreadable",
            Self::OwnersSkipped => "owners_skipped",
            Self::OwnersErrorsNotRead => "owners_errors_not_read",
            Self::BaseNotRead => "base_not_read",
            Self::NotOpen => "not_open",
        }
    }

    /// The words the TUI shows in `not known (…)`.
    pub fn words(self) -> &'static str {
        match self {
            Self::NotRead => "not read yet",
            Self::OldRead => "read for an older head",
            Self::Cut => "GitHub listed only part",
            Self::BeforeUpdate => "read before the PR's last update",
            Self::KindNotKnown => "an approver's account type not known",
            Self::RulesNotRead => "the base's rules not read whole",
            Self::FilesNotRead => "files not read for this head",
            Self::OwnersNotRead => "CODEOWNERS not read: x-ray a path",
            Self::OwnersOtherBranch => "CODEOWNERS read for another branch",
            Self::OwnersUnreadable => "CODEOWNERS too large or binary",
            Self::OwnersSkipped => "CODEOWNERS has lines gic cannot read",
            Self::OwnersErrorsNotRead => "CODEOWNERS errors not read",
            Self::BaseNotRead => "not read for this head",
            Self::NotOpen => "the PR is not open",
        }
    }
}

/// Each reviewer's latest review, as the PR view lists them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reviews {
    pub rows: Vec<Reviewer>,
    /// GitHub cut the list of approvals and change requests: a reviewer
    /// can be missing.
    pub cut: bool,
    /// Approvals of the head.
    pub on_head: OnHead,
}

/// One reviewer's latest review (their latest approval or change
/// request, else their latest review).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reviewer {
    /// Host text. `None`: GitHub gave no account.
    pub login: Option<String>,
    pub kind: AuthorKind,
    /// GitHub's state, verbatim (`APPROVED`, `DISMISSED`, …).
    pub state: String,
    pub at_ms: Option<i64>,
    pub on: On,
    /// Whether the account can write to the repo, for an approval or a
    /// change request: GitHub's opinions list (`writersOnly`) holds it.
    /// `None`: another state, or the opinions not read whole.
    pub writer: Option<bool>,
}

impl Reviewer {
    pub fn approved(&self) -> bool {
        self.state == "APPROVED"
    }
}

/// The commit a review was on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum On {
    Head,
    /// An older commit, and what came since.
    Older {
        commit: String,
        since: Since,
    },
    /// GitHub names no commit.
    NoCommit,
    /// Not read: a detail stored before gic asked.
    NotKnown,
}

/// What came after an older commit a review was on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Since {
    /// This many commits of the PR came after it.
    Commits(u64),
    /// The commit is no longer in the PR: a force push or a base change
    /// took it out.
    Gone,
    /// The PR's commits are not read whole for the head.
    NotKnown,
}

/// Approvals of the head, by the type GitHub gives each account. Only
/// accounts with write access count as people or bots.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OnHead {
    pub people: u64,
    pub bots: u64,
    /// Approvals by an account of a type gic does not know.
    pub kind_not_known: u64,
    /// Approvals by accounts without write access: GitHub does not count
    /// them.
    pub without_write: u64,
    /// Approvals whose write access is not known (opinions not read
    /// whole).
    pub write_not_known: u64,
    /// Approvals whose commit is not known: they may be of the head.
    pub commit_not_known: u64,
}

/// The base's required checks on the head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checks {
    /// Every name that must pass. Host text.
    pub required: Vec<String>,
    /// Of them, those that never reported on the head.
    pub missing: Vec<String>,
    /// Those whose newest run passed on a run again after an earlier run
    /// of the same check failed on this head: name and the run's attempt.
    pub passed_after_failing: Vec<(String, u32)>,
    /// Those whose workflow run ran again (attempt 2 or later) with no
    /// earlier run of the check in the read: every job of a run shares
    /// its attempt, so the check itself may have run once. Name and
    /// attempt.
    pub run_ran_again: Vec<(String, u32)>,
    /// Required Actions runs whose attempt was not read (stored before
    /// gic read it): one may have passed only on a run again. Another
    /// app's run has no attempt.
    pub attempt_not_known: u64,
}

/// Test files the PR changes, by the areas' rule (`files::area_of`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tests {
    pub test_files: u64,
    pub files: u64,
}

/// Who owns the PR's files, by the stored CODEOWNERS of its base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owners {
    /// `false`: the base has no CODEOWNERS file.
    pub file: bool,
    /// Each owner, the most files first.
    pub owners: Vec<Owner>,
    /// Files no rule gives an owner.
    pub without_owner: u64,
    /// CODEOWNERS lines GitHub reports errors on: left out, as GitHub
    /// leaves them out.
    pub error_lines: u64,
    /// When the CODEOWNERS file was read.
    pub read_at_ms: i64,
}

/// An owner of some of the PR's files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    /// As CODEOWNERS writes it (`@login`, `@org/team`, an email): host
    /// text.
    pub name: String,
    pub files: u64,
    /// Whether this person approved the head. `None`: a team or an email,
    /// whose people gic does not know, or approvals not known.
    pub approved_head: Option<bool>,
}

/// What landed on the base since the PR's merge base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    /// Host text.
    pub name: String,
    pub behind: u64,
    /// `true`: the base's own commits (first parents). `false`: GitHub's
    /// count, merged branches' commits too.
    pub first_parent: bool,
    /// When it was read.
    pub read_at_ms: i64,
    /// PRs that landed since and change the PR's files. `None`: the PR's
    /// own files are not read.
    pub touching: Option<u64>,
    /// PRs that landed since and may change them: a file list is cut.
    /// `None` as `touching`.
    pub may_touch: Option<u64>,
    /// Every PR that landed since was read with its files: else
    /// `touching` counts only those read.
    pub all_read: bool,
}

/// The PR's commits as the x-ray read stored them, for the head it was
/// read for (oldest first).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadCommits {
    pub head: String,
    /// The PR's base when the x-ray read them (`pr_version_reads`).
    /// `None`: not known.
    pub base: Option<String>,
    pub oids: Vec<String>,
    /// Every commit GitHub counts is listed.
    pub complete: bool,
}

/// The stored CODEOWNERS of a repo (`xray path`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredOwners {
    /// The branch it was read on. `None`: not known.
    pub branch: Option<String>,
    pub file: OwnersText,
    /// The lines GitHub reports errors on. `None`: not read.
    pub errors: Option<Vec<u32>>,
    pub fetched_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnersText {
    /// No file in the places GitHub reads.
    None,
    Text(String),
    /// Too large or binary.
    Unreadable,
}

impl PrView {
    /// With its checked facts, from what was read with it and the stored
    /// commit list and CODEOWNERS.
    pub fn with_checked(
        mut self,
        commits: Option<&HeadCommits>,
        owners: Option<&StoredOwners>,
    ) -> Self {
        self.checked = Some(of(&self, commits, owners));
        self
    }
}

/// The checked facts of a stored PR.
pub fn of(pr: &PrView, commits: Option<&HeadCommits>, owners: Option<&StoredOwners>) -> Checked {
    let head = pr.summary.details.as_ref().and_then(|d| d.head_sha.clone());
    let Some(h) = head.as_deref() else {
        return Checked {
            head,
            reviews: Fact::NotKnown(Why::NotRead),
            checks: Fact::NotKnown(Why::NotRead),
            tests: Fact::NotKnown(Why::NotRead),
            owners: Fact::NotKnown(Why::NotRead),
            base: Fact::NotKnown(Why::NotRead),
        };
    };
    let detail = match &pr.detail {
        None => Err(Why::NotRead),
        Some(d) if d.head_sha.as_deref() != Some(h) => Err(Why::OldRead),
        Some(d) => Ok(d),
    };
    // The commits read for this head and this base: a base change keeps
    // the head and changes the PR's commits.
    let for_base = |c: &&HeadCommits, d: &PrDetailView| match &d.base_oid {
        Some(base) => c.base.as_ref() == Some(base),
        None => true,
    };
    // A newer review moves the PR's update: a read before it can miss
    // one (#856). The checks keep the head's rule.
    let reviews = match detail {
        Ok(d) if !read_since_update(d, pr.summary.updated_at_ms) => {
            Fact::NotKnown(Why::BeforeUpdate)
        }
        Ok(d) => Fact::Known(reviews(
            d,
            h,
            commits.filter(|c| c.head == h && for_base(c, d)),
        )),
        Err(why) => Fact::NotKnown(why),
    };
    let checks = detail.map_or_else(Fact::NotKnown, checks);
    let files = match pr.files.as_deref() {
        Some(f) if f.head_oid == h && f.complete() => Ok(f),
        Some(f) if f.head_oid == h => Err(Why::Cut),
        _ => Err(Why::FilesNotRead),
    };
    let tests = match files {
        Ok(f) => Fact::Known(Tests {
            test_files: (f.files.iter())
                .filter(|f| crate::files::area_of(&f.path) == crate::files::Area::Tests)
                .count() as u64,
            files: f.files.len() as u64,
        }),
        Err(why) => Fact::NotKnown(why),
    };
    let base_ref = pr
        .summary
        .details
        .as_ref()
        .and_then(|d| d.base_ref.as_deref());
    let owners = match (files, owners) {
        (Err(why), _) => Fact::NotKnown(why),
        (Ok(_), None) => Fact::NotKnown(Why::OwnersNotRead),
        (Ok(f), Some(o)) if o.branch.is_some() && o.branch.as_deref() == base_ref => {
            owners_of(f, o, reviews.known(), Steps(OWNER_STEPS))
        }
        (Ok(_), Some(_)) => Fact::NotKnown(Why::OwnersOtherBranch),
    };
    let base = match &pr.drift {
        _ if pr.summary.state != gic_proto::PrState::Open => Fact::NotKnown(Why::NotOpen),
        Some(crate::drift::Drift::Read(m)) => Fact::Known(Base {
            name: m.base.clone(),
            behind: m.commits,
            first_parent: m.first_parent,
            read_at_ms: m.read_at_ms,
            touching: (m.prs.own_files).then(|| m.prs.touching().count() as u64),
            may_touch: (m.prs.own_files).then(|| m.prs.may_touch().count() as u64),
            all_read: m.prs.complete,
        }),
        _ => Fact::NotKnown(Why::BaseNotRead),
    };
    Checked {
        head,
        reviews,
        checks,
        tests,
        owners,
        base,
    }
}

/// Each reviewer once, as the PR view lists them, with the commit of
/// their review against the head `h`.
fn reviews(d: &PrDetailView, h: &str, commits: Option<&HeadCommits>) -> Reviews {
    let on = |r: &ReviewRecord| match &r.commit {
        None => On::NotKnown,
        Some(None) => On::NoCommit,
        Some(Some(c)) if c == h => On::Head,
        Some(Some(c)) => On::Older {
            commit: c.clone(),
            since: since(c, commits),
        },
    };
    let cut = d
        .opinions
        .as_ref()
        .is_some_and(|o| (o.reviews.len() as u64) < o.total);
    // The opinions list holds writers only: an approval or a change
    // request missing from it, read whole, is by an account without
    // write access, which GitHub does not count.
    let writers = d.opinions.as_ref().filter(|_| !cut);
    let writer = |r: &ReviewRecord| {
        let opinion = matches!(r.state.as_str(), "APPROVED" | "CHANGES_REQUESTED");
        let w = writers.filter(|_| opinion)?;
        Some(r.author_login.is_some() && w.reviews.iter().any(|o| o.author_login == r.author_login))
    };
    let rows: Vec<Reviewer> = (d.reviews_shown().into_iter())
        .map(|r| Reviewer {
            login: r.author_login.clone(),
            kind: r.author_kind,
            state: r.state.clone(),
            at_ms: r.submitted_at_ms,
            on: on(r),
            writer: writer(r),
        })
        .collect();
    let mut on_head = OnHead::default();
    for r in rows.iter().filter(|r| r.approved()) {
        match (&r.on, r.writer, r.kind) {
            (On::NotKnown, ..) => on_head.commit_not_known += 1,
            (On::Head, Some(false), _) => on_head.without_write += 1,
            (On::Head, None, _) => on_head.write_not_known += 1,
            (On::Head, Some(true), AuthorKind::Bot) => on_head.bots += 1,
            (On::Head, Some(true), AuthorKind::User) => on_head.people += 1,
            (On::Head, Some(true), _) => on_head.kind_not_known += 1,
            _ => {}
        }
    }
    Reviews { rows, cut, on_head }
}

/// What a `:next` row and its `/` terms say of the head's approvals
/// (#672, doc 68 bet 3: `approval:old`, `approval:bot`). Only approvals
/// GitHub counts count: by accounts with write access, not dismissed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadApprovals {
    /// An approval counts, and none is of the head: each is on an older
    /// commit, also one no longer in the PR. `None`: not known.
    pub old: Option<bool>,
    /// Approvals of the head count, and each is a bot's. `None`: not
    /// known.
    pub bots_only: Option<bool>,
    /// Why `old` or `bots_only` is not known; `None` when both are.
    pub why: Option<Why>,
    /// What came after the change requests that stand.
    pub after_request: Option<AfterRequest>,
}

/// What came after the change requests that stand on a PR: GitHub's
/// decision stays "changes requested" until the reviewer reviews again, so
/// alone it reads as work that is still to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterRequest {
    /// Each of them is on an older commit than the head.
    Pushed,
    /// Each of their reviewers is asked to review again.
    AskedAgain,
}

impl AfterRequest {
    /// The code in JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pushed => "pushed",
            Self::AskedAgain => "asked_again",
        }
    }

    /// In words, after "changes requested".
    pub fn words(self) -> &'static str {
        match self {
            Self::Pushed => "pushed since",
            Self::AskedAgain => "asked again",
        }
    }
}

/// What came after the change requests that stand on `pr`, from its
/// stored detail `d`. `None`: none stands, one is of the head, or it is
/// not known: another head's detail, one from before the PR's last
/// update, a cut list, or a review whose commit was not read.
pub fn after_request(pr: &PrSummary, d: Option<&PrDetailView>) -> Option<AfterRequest> {
    let head = pr.details.as_ref()?.head_sha.as_deref()?;
    let d = d?;
    let opinions = d.opinions.as_ref()?;
    let whole = opinions.total == opinions.reviews.len() as u64
        && d.requested_total == d.requested_reviewers.len() as u64;
    if d.head_sha.as_deref() != Some(head) || !whole || !read_since_update(d, pr.updated_at_ms) {
        return None;
    }
    let again = |login: Option<&str>| {
        let mut asked = d.requested_reviewers.iter();
        login.is_some_and(|l| asked.any(|a| a.eq_ignore_ascii_case(l)))
    };
    let stands = (opinions.reviews.iter()).filter(|r| r.state == "CHANGES_REQUESTED");
    let mut waits = stands
        .clone()
        .filter(|r| !again(r.author_login.as_deref()))
        .peekable();
    if waits.peek().is_none() {
        return (stands.count() > 0).then_some(AfterRequest::AskedAgain);
    }
    waits
        .all(|r| matches!(&r.commit, Some(Some(on)) if on != head))
        .then_some(AfterRequest::Pushed)
}

impl Default for HeadApprovals {
    fn default() -> Self {
        Self::not_known(Why::NotRead)
    }
}

impl HeadApprovals {
    fn not_known(why: Why) -> Self {
        Self {
            old: None,
            bots_only: None,
            why: Some(why),
            after_request: None,
        }
    }
}

/// The head's approvals of a stored PR, from its stored detail `d`: the
/// detail `:next` already reads, so no read more. The detail must be of
/// the row's head and read at or after the PR's last update: a newer
/// approval can be missing from an older read.
pub fn head_approvals(pr: &PrSummary, d: Option<&PrDetailView>) -> HeadApprovals {
    let Some(h) = pr.details.as_ref().and_then(|d| d.head_sha.as_deref()) else {
        return HeadApprovals::not_known(Why::NotRead);
    };
    let Some(d) = d else {
        return HeadApprovals::not_known(Why::NotRead);
    };
    if d.head_sha.as_deref() != Some(h) {
        return HeadApprovals::not_known(Why::OldRead);
    }
    if !read_since_update(d, pr.updated_at_ms) {
        return HeadApprovals::not_known(Why::BeforeUpdate);
    }
    let r = reviews(d, h, None);
    // An approval whose write access or commit gic did not read: it may
    // count, and may be of the head.
    let mut unread = None;
    let (mut older, mut people, mut bots, mut kind_not_known) = (false, false, false, false);
    for a in r.rows.iter().filter(|r| r.approved()) {
        match (a.writer, &a.on) {
            (None, _) if r.cut => unread = unread.or(Some(Why::Cut)),
            (None, _) | (Some(true), On::NotKnown) => unread = unread.or(Some(Why::NotRead)),
            (Some(false), _) => {}
            (Some(true), On::Head) => match a.kind {
                AuthorKind::Bot => bots = true,
                AuthorKind::User => people = true,
                _ => kind_not_known = true,
            },
            // An older commit, also one no longer in the PR, or one
            // GitHub no longer names: not the head.
            (Some(true), On::Older { .. } | On::NoCommit) => older = true,
        }
    }
    // A known approval of the head answers what the others leave open.
    let old = match unread {
        _ if people || bots || kind_not_known => Some(false),
        Some(_) => None,
        None => Some(older),
    };
    let bots_only = match unread {
        _ if people => Some(false),
        Some(_) => None,
        None if kind_not_known => None,
        None => Some(bots),
    };
    let why = unread.or(kind_not_known.then_some(Why::KindNotKnown));
    HeadApprovals {
        old,
        bots_only,
        why: why.filter(|_| old.is_none() || bots_only.is_none()),
        after_request: after_request(pr, Some(d)),
    }
}

/// The detail `d` was read at or after the PR's last update the cache
/// holds (`updated_at_ms`): no newer review can be missing from it.
fn read_since_update(d: &PrDetailView, updated_at_ms: i64) -> bool {
    d.pr_updated_at_ms.is_some_and(|u| u >= updated_at_ms)
}

/// What came after commit `c` in the PR's commits read for the head.
fn since(c: &str, commits: Option<&HeadCommits>) -> Since {
    match commits {
        Some(l) if l.complete => match l.oids.iter().position(|o| o == c) {
            Some(i) => Since::Commits((l.oids.len() - 1 - i) as u64),
            None => Since::Gone,
        },
        _ => Since::NotKnown,
    }
}

/// The required checks of a detail read for the row's head.
fn checks(d: &PrDetailView) -> Fact<Checks> {
    let Some(rules) = d.merge.as_ref().and_then(|m| m.rules.as_ref()) else {
        return Fact::NotKnown(Why::RulesNotRead);
    };
    if !rules.complete {
        return Fact::NotKnown(Why::RulesNotRead);
    }
    if (d.checks.len() as u64) < d.checks_total {
        return Fact::NotKnown(Why::Cut);
    }
    let r = crate::merge::required_checks(rules, &d.checks, d.events_known);
    let (kept, _) = newest(&d.checks, d.events_known);
    // An earlier run of the same check that failed on this head: a run
    // started again leaves its older runs in GitHub's list (`newest`).
    // Without events, runs of a push and of a PR cannot be told apart.
    let run_id = |c: &crate::cache::CheckRecord| {
        c.key
            .strip_prefix("run:")
            .and_then(|id| id.parse::<u64>().ok())
    };
    let failed_before = |c: &crate::cache::CheckRecord| {
        d.events_known
            && d.checks.iter().any(|e| {
                crate::checks::same(e) == crate::checks::same(c)
                    && e.key != c.key
                    && run_id(e).zip(run_id(c)).is_some_and(|(e, c)| e < c)
                    && outcome(e) == Outcome::Failed
            })
    };
    let mut passed_after_failing = Vec::new();
    let mut run_ran_again = Vec::new();
    let mut attempt_not_known = 0;
    let counts = |c: &crate::cache::CheckRecord| match c.is_required {
        Some(is) => is,
        None => rules.requires(c),
    };
    for c in kept
        .into_iter()
        .filter(|c| r.names.contains(&c.name) && counts(c))
    {
        // Only an Actions run has an attempt: another app's run has none.
        if c.kind != crate::cache::CheckKind::Run || c.workflow.is_none() {
            continue;
        }
        match c.attempt {
            None => attempt_not_known += 1,
            // Every job of a run shares its attempt: a pass on a run
            // again is claimed only when this check failed before.
            Some(n) if n > 1 && outcome(c) == Outcome::Passed && failed_before(c) => {
                passed_after_failing.push((c.name.clone(), n));
            }
            Some(n) if n > 1 => run_ran_again.push((c.name.clone(), n)),
            Some(_) => {}
        }
    }
    Fact::Known(Checks {
        required: r.names,
        missing: r.missing,
        passed_after_failing,
        run_ran_again,
        attempt_not_known,
    })
}

/// The matcher's budget for all files of a PR, and for the one path of
/// `xray path`, about 2 s. The match runs
/// on the cache's read thread, and the file is host text: 512 KB of short
/// patterns took 3.8 s for one path, and a PR has up to 3,000.
pub(crate) const OWNER_STEPS: usize = 200_000_000;

/// Who owns the files of `list` by a CODEOWNERS file; not known when it
/// takes more than `left` steps.
fn owners_of(
    list: &crate::files::FileList,
    stored: &StoredOwners,
    reviews: Option<&Reviews>,
    mut left: Steps,
) -> Fact<Owners> {
    let text = match &stored.file {
        OwnersText::None => {
            return Fact::Known(Owners {
                file: false,
                owners: Vec::new(),
                without_owner: list.files.len() as u64,
                error_lines: 0,
                read_at_ms: stored.fetched_at_ms,
            });
        }
        OwnersText::Unreadable => return Fact::NotKnown(Why::OwnersUnreadable),
        OwnersText::Text(t) => t,
    };
    let Some(errors) = &stored.errors else {
        return Fact::NotKnown(Why::OwnersErrorsNotRead);
    };
    let mut parsed = crate::xray::codeowners::File::parse(text);
    if !parsed.skipped.is_empty() {
        return Fact::NotKnown(Why::OwnersSkipped);
    }
    // GitHub leaves out a line it reports an error on: so does gic.
    let before = parsed.rules.len();
    let errors: HashSet<usize> = errors.iter().map(|&l| l as usize).collect();
    parsed.rules.retain(|r| !errors.contains(&r.line));
    let error_lines = (before - parsed.rules.len()) as u64;
    let mut counts: BTreeMap<&str, u64> = BTreeMap::new();
    let mut without_owner = 0;
    for f in &list.files {
        let Ok(rule) = parsed.rule_within(&f.path, &mut left) else {
            return Fact::NotKnown(Why::OwnersUnreadable);
        };
        match rule.filter(|r| !r.owners.is_empty()) {
            Some(rule) => {
                for o in &rule.owners {
                    *counts.entry(o.as_str()).or_default() += 1;
                }
            }
            None => without_owner += 1,
        }
    }
    // A person, by login: whether they approved the head. Logins do not
    // tell case apart on GitHub.
    let approved = |name: &str| {
        let login = name.strip_prefix('@').filter(|l| !l.contains('/'))?;
        let r = reviews?;
        if r.on_head.commit_not_known > 0 || r.on_head.write_not_known > 0 {
            return None;
        }
        Some(r.rows.iter().any(|r| {
            r.approved()
                && r.on == On::Head
                && r.writer == Some(true)
                && r.login
                    .as_deref()
                    .is_some_and(|l| l.eq_ignore_ascii_case(login))
        }))
    };
    let mut owners: Vec<Owner> = counts
        .into_iter()
        .map(|(name, files)| Owner {
            name: name.to_owned(),
            files,
            approved_head: approved(name),
        })
        .collect();
    owners.sort_by(|a, b| b.files.cmp(&a.files).then_with(|| a.name.cmp(&b.name)));
    Fact::Known(Owners {
        file: true,
        owners,
        without_owner,
        error_lines,
        read_at_ms: stored.fetched_at_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{CheckKind, CheckRecord, Opinionated, PrDetailsView, PrSummary};
    use crate::files::{ChangedFile, FileList};
    use crate::merge::{BaseRules, MergeFacts};
    use gic_proto::{Host, PrId, PrRef, PrState};

    fn oid(c: char) -> String {
        c.to_string().repeat(40)
    }

    /// The head of every fixture.
    fn head() -> String {
        oid('f')
    }

    fn summary() -> PrSummary {
        PrSummary {
            id: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number: 4812,
            },
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: "acme/api-gateway".into(),
                number: 4812,
            },
            title: "Fix token refresh race".into(),
            author_login: Some("mkoenig".into()),
            author_kind: AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            labels_whole: true,
            comments_count: 0,
            created_at_ms: 1,
            updated_at_ms: 2,
            fetched_at_ms: 3,
            details: Some(PrDetailsView {
                runs: None,
                stack: None,
                read_by_viewer: None,
                base_ref: Some("main".into()),
                head_ref: None,
                my_review: None,
                review_decision: None,
                ci_state: None,
                head_sha: Some(head()),
                fetched_at_ms: 3,
                ci_known: false,
                ci_at_ms: 3,
                waiting: None,
                waiting_not_known: None,
                asked_at_ms: None,
                since: None,
                links: None,
                head_at_ms: None,
                retention: crate::ci::Retention::default(),
                review_known: false,
                opinions: None,
                size: None,
                mergeable: None,
                areas: None,
                auto_merge: None,
            }),
            seen_ms: None,
        }
    }

    fn review(
        who: &str,
        kind: AuthorKind,
        state: &str,
        commit: Option<Option<char>>,
    ) -> ReviewRecord {
        ReviewRecord {
            author_login: Some(who.into()),
            author_kind: kind,
            author_association: None,
            state: state.into(),
            submitted_at_ms: Some(5),
            body: None,
            commit: commit.map(|c| c.map(oid)),
        }
    }

    fn check(name: &str, conclusion: &str, attempt: Option<u32>) -> CheckRecord {
        run(name.len() as u64, name, conclusion, attempt)
    }

    /// A check run by its run ID: a higher ID is a newer run.
    fn run(id: u64, name: &str, conclusion: &str, attempt: Option<u32>) -> CheckRecord {
        CheckRecord {
            key: format!("run:{id}"),
            kind: CheckKind::Run,
            name: name.into(),
            workflow: Some("CI".into()),
            event: Some("pull_request".into()),
            status: Some("COMPLETED".into()),
            conclusion: Some(conclusion.into()),
            started_at_ms: Some(1),
            completed_at_ms: Some(2),
            url: None,
            attempt,
            description: None,
            app_id: None,
            is_required: None,
        }
    }

    fn rules(required: &[&str]) -> MergeFacts {
        MergeFacts {
            state: Some("BLOCKED".into()),
            mergeable: Some("MERGEABLE".into()),
            queue: None,
            rules: Some(BaseRules {
                required_checks: required.iter().map(|n| (*n).to_owned()).collect(),
                checks: Vec::new(),
                required_approvals: Some(1),
                threads_must_resolve: false,
                complete: true,
            }),
            below: None,
            auto_merge: Default::default(),
        }
    }

    /// A PR read for the head, with these latest reviews, their opinions,
    /// checks and files.
    fn view(reviews: Vec<ReviewRecord>, checks: Vec<CheckRecord>, files: &[&str]) -> PrView {
        let opinions = reviews
            .iter()
            .filter(|r| matches!(r.state.as_str(), "APPROVED" | "CHANGES_REQUESTED"))
            .cloned()
            .collect::<Vec<_>>();
        PrView {
            summary: summary(),
            body: String::new(),
            doc: std::sync::Arc::new(crate::markdown::Doc::parse("")),
            code: Default::default(),
            node_id: "PR_1".into(),
            detail: Some(PrDetailView {
                pending_review: None,
                asks: None,
                base_oid: Some(oid('0')),
                ci_state: None,
                fetched_at_ms: 9,
                // Read at the PR's last update: its reviews are current.
                pr_updated_at_ms: Some(2),
                checks_at_ms: 9,
                head_sha: Some(head()),
                checks_total: checks.len() as u64,
                checks,
                check_medians: Vec::new(),
                run_again: Vec::new(),
                events_known: true,
                merge: Some(rules(&["build", "docs-check", "e2e"])),
                opinions: Some(Opinionated {
                    total: opinions.len() as u64,
                    reviews: opinions,
                }),
                reviews,
                requested_reviewers: vec![],
                requested_total: 0,
                threads: vec![],
                threads_total: 0,
                thread_commits: Default::default(),
                merge_oid: None,
                stack_layers: None,
                conversation: None,
                life: None,
            }),
            since_review: None,
            landing: None,
            files: Some(std::sync::Arc::new(FileList {
                head_oid: head(),
                base_ref: "main".into(),
                files: (files.iter())
                    .map(|p| ChangedFile {
                        path: (*p).into(),
                        additions: 1,
                        deletions: 0,
                        change: None,
                    })
                    .collect(),
                total: files.len() as u64,
                fetched_at_ms: 9,
            })),
            overlap: None,
            drift: None,
            standing: None,
            checked: None,
            main_ci_time: None,
            review_wait: None,
        }
    }

    /// The x-ray's commits: `a`, `b`, `c`, then the head.
    fn commits() -> HeadCommits {
        HeadCommits {
            head: head(),
            base: Some(oid('0')),
            oids: vec![oid('a'), oid('b'), oid('c'), head()],
            complete: true,
        }
    }

    fn rows(c: &Checked) -> Vec<(String, String, On)> {
        let r = c.reviews.known().expect("reviews known");
        (r.rows.iter())
            .map(|x| (x.login.clone().unwrap(), x.state.clone(), x.on.clone()))
            .collect()
    }

    /// The mockup's PR: an approval of an older commit, a bot's of the
    /// head, a change request on a commit a force push took out, a
    /// dismissed approval, and one stored before gic asked.
    #[test]
    fn each_review_says_the_commit_it_was_on_and_what_came_since() {
        use AuthorKind::{Bot, User};
        let v = view(
            vec![
                review("lena", User, "APPROVED", Some(Some('b'))),
                review("copilot", Bot, "APPROVED", Some(Some('f'))),
                review("akira", User, "CHANGES_REQUESTED", Some(Some('9'))),
                review("mo", User, "DISMISSED", Some(Some('a'))),
                review("old", User, "APPROVED", None),
                review("gone", User, "COMMENTED", Some(None)),
            ],
            vec![],
            &[],
        );
        let c = of(&v, Some(&commits()), None);
        let older = |c: char, since| On::Older {
            commit: oid(c),
            since,
        };
        assert_eq!(
            rows(&c),
            [
                (
                    "lena".into(),
                    "APPROVED".into(),
                    older('b', Since::Commits(2))
                ),
                ("copilot".into(), "APPROVED".into(), On::Head),
                (
                    "akira".into(),
                    "CHANGES_REQUESTED".into(),
                    older('9', Since::Gone)
                ),
                (
                    "mo".into(),
                    "DISMISSED".into(),
                    older('a', Since::Commits(3))
                ),
                ("old".into(), "APPROVED".into(), On::NotKnown),
                ("gone".into(), "COMMENTED".into(), On::NoCommit),
            ]
        );
        // A dismissed approval and an older one do not approve the head;
        // one whose commit is not known may.
        let r = c.reviews.known().unwrap();
        assert_eq!(
            r.on_head,
            OnHead {
                people: 0,
                bots: 1,
                kind_not_known: 0,
                without_write: 0,
                write_not_known: 0,
                commit_not_known: 1,
            }
        );
        assert!(!r.cut);
        // Without the x-ray's commits for this head, what came since is
        // not known.
        let mut other = commits();
        other.head = oid('e');
        for commits in [None, Some(&other)] {
            let c = of(&v, commits, None);
            assert_eq!(rows(&c)[0].2, older('b', Since::NotKnown));
            assert_eq!(rows(&c)[2].2, older('9', Since::NotKnown));
        }
    }

    /// A bot's approval alone, and none at all: no person approved.
    #[test]
    fn a_bot_approval_is_no_persons_and_no_review_is_none() {
        let bot = view(
            vec![review(
                "copilot",
                AuthorKind::Bot,
                "APPROVED",
                Some(Some('f')),
            )],
            vec![],
            &[],
        );
        let r = of(&bot, None, None).reviews;
        let on_head = r.known().unwrap().on_head;
        assert_eq!((on_head.people, on_head.bots), (0, 1));
        let none = of(&view(vec![], vec![], &[]), None, None);
        let r = none.reviews.known().unwrap();
        assert!(r.rows.is_empty());
        assert_eq!(r.on_head, OnHead::default());
    }

    /// Review of #850: required `build` and `e2e` in one workflow; e2e
    /// fails, "re-run failed jobs" runs it again and it passes. Every job
    /// of the run says attempt 2, build too, which ran once. Only e2e,
    /// whose earlier run failed on this head, passed after failing; of
    /// build gic says only that its run ran again.
    #[test]
    fn a_pass_after_failing_needs_a_failed_run_of_the_same_check() {
        let v = view(
            vec![],
            vec![
                run(10, "build", "SUCCESS", Some(2)),
                run(11, "e2e", "FAILURE", Some(2)),
                run(20, "e2e", "SUCCESS", Some(2)),
                check("lint", "SUCCESS", Some(3)),
            ],
            &[],
        );
        let c = of(&v, None, None);
        assert_eq!(
            c.checks,
            Fact::Known(Checks {
                required: vec!["build".into(), "docs-check".into(), "e2e".into()],
                missing: vec!["docs-check".into()],
                passed_after_failing: vec![("e2e".into(), 2)],
                run_ran_again: vec![("build".into(), 2)],
                attempt_not_known: 0,
            })
        );
        // A failed run of another event is another check; without events
        // no run can be told apart: nothing failed first.
        let mut push = v.clone();
        push.detail.as_mut().unwrap().checks[1].event = Some("push".into());
        let k = of(&push, None, None).checks;
        assert!(k.known().unwrap().passed_after_failing.is_empty());
        let mut old = v.clone();
        old.detail.as_mut().unwrap().events_known = false;
        let k = of(&old, None, None).checks;
        assert!(k.known().unwrap().passed_after_failing.is_empty());
    }

    /// A required check whose attempt was not read.
    #[test]
    fn required_checks_say_what_never_reported_and_what_ran_again() {
        let v = view(
            vec![],
            vec![
                check("build", "SUCCESS", Some(1)),
                check("e2e", "SUCCESS", Some(1)),
            ],
            &[],
        );
        let mut v = v;
        v.detail.as_mut().unwrap().checks[0].attempt = None;
        let c = of(&v, None, None);
        assert_eq!(c.checks.known().unwrap().attempt_not_known, 1);
        // Another app's run (no workflow) has no attempt to read.
        v.detail.as_mut().unwrap().checks[0].workflow = None;
        let c = of(&v, None, None);
        assert_eq!(c.checks.known().unwrap().attempt_not_known, 0);
    }

    /// Review of #850: an approval by an account without write access is
    /// in GitHub's latest reviews but not in its opinions (`writersOnly`):
    /// GitHub does not count it, and neither does "a person approved".
    /// With the opinions not read, its access is not known.
    #[test]
    fn an_approval_without_write_access_is_counted_apart() {
        use AuthorKind::User;
        let mut v = view(
            vec![
                review("maintainer", User, "APPROVED", Some(Some('f'))),
                review("drive-by", User, "APPROVED", Some(Some('f'))),
            ],
            vec![],
            &[],
        );
        let d = v.detail.as_mut().unwrap();
        d.opinions = Some(Opinionated {
            reviews: d.reviews[..1].to_vec(),
            total: 1,
        });
        let r = of(&v, None, None).reviews;
        let r = r.known().unwrap();
        assert_eq!(
            (
                r.on_head.people,
                r.on_head.without_write,
                r.on_head.write_not_known
            ),
            (1, 1, 0)
        );
        assert_eq!(r.rows[1].writer, Some(false));
        v.detail.as_mut().unwrap().opinions = None;
        let r = of(&v, None, None).reviews;
        let h = r.known().unwrap().on_head;
        assert_eq!((h.people, h.without_write, h.write_not_known), (0, 0, 2));
    }

    /// Review of #850: a base change keeps the head and changes the PR's
    /// commits: a list read for another base says nothing of "since".
    #[test]
    fn commits_of_another_base_say_nothing_since() {
        let v = view(
            vec![review(
                "lena",
                AuthorKind::User,
                "APPROVED",
                Some(Some('b')),
            )],
            vec![],
            &[],
        );
        let since =
            |c: &HeadCommits| match &of(&v, Some(c), None).reviews.known().unwrap().rows[0].on {
                On::Older { since, .. } => *since,
                other => panic!("{other:?}"),
            };
        assert_eq!(since(&commits()), Since::Commits(2));
        let mut moved = commits();
        moved.base = Some(oid('1'));
        assert_eq!(since(&moved), Since::NotKnown);
        moved.base = None;
        assert_eq!(since(&moved), Since::NotKnown);
    }

    /// A cut read says so: reviews, checks and files.
    #[test]
    fn a_cut_read_says_so() {
        let mut v = view(
            vec![review(
                "lena",
                AuthorKind::User,
                "APPROVED",
                Some(Some('f')),
            )],
            vec![check("build", "SUCCESS", Some(1))],
            &["src/a.rs"],
        );
        let d = v.detail.as_mut().unwrap();
        d.opinions.as_mut().unwrap().total = 120;
        d.checks_total = 140;
        let files = std::sync::Arc::make_mut(v.files.as_mut().unwrap());
        files.total = 3_400;
        let c = of(&v, None, None);
        assert!(c.reviews.known().unwrap().cut);
        assert_eq!(c.checks, Fact::NotKnown(Why::Cut));
        assert_eq!(c.tests, Fact::NotKnown(Why::Cut));
        assert_eq!(c.owners, Fact::NotKnown(Why::Cut));
    }

    /// Facts of another head, or of no read, are not known: never "none".
    #[test]
    fn a_read_of_another_head_is_not_known() {
        let mut v = view(vec![], vec![], &["src/a.rs"]);
        v.detail.as_mut().unwrap().head_sha = Some(oid('e'));
        std::sync::Arc::make_mut(v.files.as_mut().unwrap()).head_oid = oid('e');
        let c = of(&v, None, None);
        assert_eq!(c.reviews, Fact::NotKnown(Why::OldRead));
        assert_eq!(c.checks, Fact::NotKnown(Why::OldRead));
        assert_eq!(c.tests, Fact::NotKnown(Why::FilesNotRead));
        assert_eq!(c.base, Fact::NotKnown(Why::BaseNotRead));
        v.detail = None;
        assert_eq!(of(&v, None, None).reviews, Fact::NotKnown(Why::NotRead));
        v.summary.details.as_mut().unwrap().head_sha = None;
        let c = of(&v, None, None);
        assert_eq!((c.head, c.checks), (None, Fact::NotKnown(Why::NotRead)));
    }

    /// #856: a detail read before the PR's last update (same head) can
    /// miss a newer review. Its reviews and the head's approvals are not
    /// known, never "no person approved the head"; an owner's approval
    /// is not known. Facts with their own reads keep them.
    #[test]
    fn reviews_read_before_the_last_update_are_not_known() {
        let mut v = view(
            vec![review(
                "copilot",
                AuthorKind::Bot,
                "APPROVED",
                Some(Some('f')),
            )],
            vec![],
            &["src/a.rs"],
        );
        let owners = StoredOwners {
            branch: Some("main".into()),
            file: OwnersText::Text("* @lena\n".into()),
            errors: Some(vec![]),
            fetched_at_ms: 7,
        };
        let c = of(&v, None, Some(&owners));
        assert_eq!(c.reviews.known().unwrap().on_head.people, 0);
        let lena = |c: &Checked| c.owners.known().unwrap().owners[0].approved_head;
        assert_eq!(lena(&c), Some(false));
        // A person approved the head after the read: GitHub moved the
        // PR's update, the stored detail did not see it.
        v.summary.updated_at_ms = 3;
        let c = of(&v, None, Some(&owners));
        assert_eq!(c.reviews, Fact::NotKnown(Why::BeforeUpdate));
        assert_eq!(lena(&c), None);
        assert!(c.checks.known().is_some() && c.tests.known().is_some());
        // A detail stored before gic kept the PR's update.
        v.summary.updated_at_ms = 2;
        v.detail.as_mut().unwrap().pr_updated_at_ms = None;
        let c = of(&v, None, Some(&owners));
        assert_eq!(c.reviews, Fact::NotKnown(Why::BeforeUpdate));
        // Read after the update: known again.
        v.detail.as_mut().unwrap().pr_updated_at_ms = Some(4);
        assert!(of(&v, None, None).reviews.known().is_some());
    }

    /// Test files by the areas' rule; owners by the stored CODEOWNERS of
    /// the base, the last rule that matches.
    #[test]
    fn tests_and_owners_of_the_files() {
        let v = view(
            vec![review(
                "Lena",
                AuthorKind::User,
                "APPROVED",
                Some(Some('f')),
            )],
            vec![],
            &["src/a.rs", "src/a_test.go", "README", "docs/x.md"],
        );
        let owners = |branch: &str, text: &str| StoredOwners {
            branch: Some(branch.into()),
            file: OwnersText::Text(text.into()),
            errors: Some(vec![]),
            fetched_at_ms: 7,
        };
        let file = "* @acme/core\nsrc/ @lena\ndocs/\n";
        let c = of(&v, None, Some(&owners("main", file)));
        assert_eq!(
            c.tests,
            Fact::Known(Tests {
                test_files: 1,
                files: 4
            })
        );
        assert_eq!(
            c.owners,
            Fact::Known(Owners {
                file: true,
                owners: vec![
                    Owner {
                        name: "@lena".into(),
                        files: 2,
                        approved_head: Some(true),
                    },
                    Owner {
                        name: "@acme/core".into(),
                        files: 1,
                        approved_head: None,
                    },
                ],
                without_owner: 1,
                error_lines: 0,
                read_at_ms: 7,
            })
        );
        // GitHub reports an error on line 2: it leaves that line out, so
        // the src files fall to line 1's owner. Errors not read: not known.
        let mut with_errors = owners("main", file);
        with_errors.errors = Some(vec![2]);
        let o = of(&v, None, Some(&with_errors)).owners;
        let o = o.known().expect("owners known");
        assert_eq!(
            (o.owners[0].name.as_str(), o.owners[0].files),
            ("@acme/core", 3)
        );
        assert_eq!(o.error_lines, 1);
        with_errors.errors = None;
        let o = of(&v, None, Some(&with_errors)).owners;
        assert_eq!(o, Fact::NotKnown(Why::OwnersErrorsNotRead));
        let other = of(&v, None, Some(&owners("release", file)));
        assert_eq!(other.owners, Fact::NotKnown(Why::OwnersOtherBranch));
        let skipped = of(&v, None, Some(&owners("main", "!x @a\n")));
        assert_eq!(skipped.owners, Fact::NotKnown(Why::OwnersSkipped));
        // A file with more rules than the budget: never half an answer.
        let long = owners("main", &"*.rs @a\n".repeat(100));
        let list = v.files.as_ref().expect("a file list");
        let some = |left| owners_of(list, &long, None, Steps(left));
        assert_eq!(some(1_000), Fact::NotKnown(Why::OwnersUnreadable));
        assert!(some(1_000_000).known().is_some());
        assert_eq!(
            of(&v, None, None).owners,
            Fact::NotKnown(Why::OwnersNotRead)
        );
    }

    /// `:next` and `/` (#672 part 2): `approval:old` when every approval
    /// that counts is on an older commit, also one no longer in the PR;
    /// `approval:bot` when the head's approvals that count are bots'
    /// only. Approvals without write access do not count, as GitHub does
    /// not count them; a dismissed one is no approval.
    #[test]
    fn the_heads_approvals_say_old_and_bots_only() {
        use AuthorKind::{Bot, User};
        let facts = |reviews: Vec<ReviewRecord>| {
            let mut v = view(reviews, vec![], &[]);
            let d = v.detail.as_mut().unwrap();
            d.pr_updated_at_ms = Some(v.summary.updated_at_ms);
            let a = head_approvals(&v.summary, v.detail.as_ref());
            (a.old, a.bots_only, a.why)
        };
        let known = |old, bots| (Some(old), Some(bots), None);
        let lena = |c| review("lena", User, "APPROVED", Some(c));
        let copilot = |c| review("copilot", Bot, "APPROVED", Some(c));
        assert_eq!(facts(vec![lena(Some('b'))]), known(true, false));
        // A commit a force push took out, and one GitHub no longer names.
        assert_eq!(facts(vec![lena(Some('9'))]), known(true, false));
        assert_eq!(facts(vec![lena(None)]), known(true, false));
        assert_eq!(
            facts(vec![lena(Some('b')), copilot(Some('f'))]),
            known(false, true)
        );
        assert_eq!(
            facts(vec![lena(Some('f')), copilot(Some('f'))]),
            known(false, false)
        );
        assert_eq!(facts(vec![]), known(false, false));
        let dismissed = review("mo", User, "DISMISSED", Some(Some('b')));
        assert_eq!(facts(vec![dismissed]), known(false, false));
        // A change request is no approval.
        let changes = review("akira", User, "CHANGES_REQUESTED", Some(Some('b')));
        assert_eq!(facts(vec![changes, copilot(Some('f'))]), known(false, true));

        // A drive-by approval of the head does not count: the
        // maintainer's older one is the only approval that does.
        let mut v = view(
            vec![
                review("maintainer", User, "APPROVED", Some(Some('b'))),
                review("drive-by", User, "APPROVED", Some(Some('f'))),
            ],
            vec![],
            &[],
        );
        let d = v.detail.as_mut().unwrap();
        d.pr_updated_at_ms = Some(2);
        d.opinions = Some(Opinionated {
            reviews: d.reviews[..1].to_vec(),
            total: 1,
        });
        let a = head_approvals(&v.summary, v.detail.as_ref());
        assert_eq!((a.old, a.bots_only, a.why), known(true, false));
    }

    /// A change request stands until its reviewer reviews again: whether
    /// each is on an older commit, or asked for again. One of the head, or
    /// a fact gic did not read, says neither.
    #[test]
    fn a_change_request_says_what_came_after_it() {
        use AuthorKind::User;
        let asks = |who, on| review(who, User, "CHANGES_REQUESTED", on);
        let after = |reviews: Vec<ReviewRecord>, change: &dyn Fn(&mut PrView)| {
            let mut v = view(reviews, vec![], &[]);
            let d = v.detail.as_mut().unwrap();
            d.pr_updated_at_ms = Some(2);
            (d.requested_reviewers, d.requested_total) = (vec![], 0);
            change(&mut v);
            after_request(&v.summary, v.detail.as_ref())
        };
        let same = |_: &mut PrView| {};
        let (old, head) = (Some(Some('b')), Some(Some('f')));
        let (pushed, asked) = (Some(AfterRequest::Pushed), Some(AfterRequest::AskedAgain));
        assert_eq!(after(vec![asks("lena", old)], &same), pushed);
        assert_eq!(after(vec![asks("lena", head)], &same), None);
        assert_eq!(
            after(vec![asks("lena", old), asks("mo", head)], &same),
            None
        );
        let lena = |v: &mut PrView| {
            let d = v.detail.as_mut().unwrap();
            (d.requested_reviewers, d.requested_total) = (vec!["Lena".into()], 1);
        };
        assert_eq!(after(vec![asks("lena", head)], &lena), asked);
        assert_eq!(
            after(vec![asks("lena", old), asks("mo", old)], &lena),
            pushed
        );
        // No change request stands, or the facts are not whole.
        let approves = review("lena", User, "APPROVED", old);
        assert_eq!(after(vec![approves], &same), None);
        assert_eq!(after(vec![asks("lena", None)], &same), None);
        let cut = |v: &mut PrView| v.detail.as_mut().unwrap().opinions.as_mut().unwrap().total = 9;
        assert_eq!(after(vec![asks("lena", old)], &cut), None);
        let more = |v: &mut PrView| v.detail.as_mut().unwrap().requested_total = 1;
        assert_eq!(after(vec![asks("lena", old)], &more), None);
        let moved = |v: &mut PrView| v.summary.details.as_mut().unwrap().head_sha = Some(oid('e'));
        assert_eq!(after(vec![asks("lena", old)], &moved), None);
        let updated = |v: &mut PrView| v.summary.updated_at_ms = 3;
        assert_eq!(after(vec![asks("lena", old)], &updated), None);
    }

    /// A fact gic did not read is not known, with its reason: neither
    /// `approval:old` nor its negation finds the row. What is known
    /// still answers: a person's approval of the head is no old approval
    /// and no bots' only.
    #[test]
    fn the_heads_approvals_not_read_are_not_known() {
        use AuthorKind::{Bot, User};
        let approvals = |reviews: Vec<ReviewRecord>, change: &dyn Fn(&mut PrView)| {
            let mut v = view(reviews, vec![], &[]);
            v.detail.as_mut().unwrap().pr_updated_at_ms = Some(2);
            change(&mut v);
            let a = head_approvals(&v.summary, v.detail.as_ref());
            (a.old, a.bots_only, a.why)
        };
        let none = |why| (None, None, Some(why));
        let lena = |c| review("lena", User, "APPROVED", c);
        let old = || vec![lena(Some(Some('b')))];
        let same = |_: &mut PrView| {};
        // Stored before gic asked for the review's commit.
        assert_eq!(approvals(vec![lena(None)], &same), none(Why::NotRead));
        let on_head = review("ana", User, "APPROVED", Some(Some('f')));
        assert_eq!(
            approvals(vec![lena(None), on_head], &same),
            (Some(false), Some(false), None),
        );
        // No detail; no head; a read of another head; a read before the
        // PR's last update (a new approval can be missing).
        let no_detail = |v: &mut PrView| v.detail = None;
        assert_eq!(approvals(old(), &no_detail), none(Why::NotRead));
        let no_head = |v: &mut PrView| v.summary.details.as_mut().unwrap().head_sha = None;
        assert_eq!(approvals(old(), &no_head), none(Why::NotRead));
        let moved = |v: &mut PrView| v.summary.details.as_mut().unwrap().head_sha = Some(oid('e'));
        assert_eq!(approvals(old(), &moved), none(Why::OldRead));
        let updated = |v: &mut PrView| v.summary.updated_at_ms = 3;
        assert_eq!(approvals(old(), &updated), none(Why::BeforeUpdate));
        let never = |v: &mut PrView| v.detail.as_mut().unwrap().pr_updated_at_ms = None;
        assert_eq!(approvals(old(), &never), none(Why::BeforeUpdate));
        // Write access not known: the opinions not read, or cut.
        let unread = |v: &mut PrView| v.detail.as_mut().unwrap().opinions = None;
        assert_eq!(approvals(old(), &unread), none(Why::NotRead));
        let cut = |v: &mut PrView| v.detail.as_mut().unwrap().opinions.as_mut().unwrap().total = 9;
        assert_eq!(approvals(old(), &cut), none(Why::Cut));
        // An approver of the head whose account type gic does not know.
        let odd = review("ghost", AuthorKind::Unknown, "APPROVED", Some(Some('f')));
        let bot = review("copilot", Bot, "APPROVED", Some(Some('f')));
        assert_eq!(
            approvals(vec![odd, bot], &same),
            (Some(false), None, Some(Why::KindNotKnown)),
        );
    }
}
