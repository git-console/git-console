//! What the cursor is on (NEX-441, doc 73): one answer per view, from what
//! the view holds. `d`, `C` and `T` act on its PR (`keys::dispatch`), so
//! a view with rows gives its subject and takes them as they are.
//!
//! A subject borrows from the view and is asked for in each frame: it
//! never reads, searches or allocates.

use gic_core::cache::{IssuePage, PrDetailView, PrSummary, StoredIssue};
use gic_core::grammar::PrTarget;
use gic_core::issues::{Fix, fix_of};
use gic_core::landed::{LandedRow, PrLanding};

use crate::action::{Action, Goal};

/// A PR as a row names it.
#[derive(Debug, Clone, Copy)]
pub enum PrAt<'a> {
    /// The row holds it.
    Row(&'a PrSummary),
    /// Its repo (`owner/name`) and number only.
    Number(&'a str, u64),
}

impl PrAt<'_> {
    pub fn repo(&self) -> &str {
        match self {
            Self::Row(pr) => &pr.pr_ref.full_name,
            Self::Number(repo, _) => repo,
        }
    }

    pub fn number(&self) -> u64 {
        match self {
            Self::Row(pr) => pr.pr_ref.number,
            Self::Number(_, number) => *number,
        }
    }

    /// What opens `goal` of it: at once from a row, else once it is found.
    pub fn open(&self, goal: Goal) -> Action {
        match *self {
            Self::Row(pr) => goal.open(Box::new(pr.clone())),
            Self::Number(repo, number) => Action::Find(
                PrTarget::Ref {
                    host: None,
                    full_name: repo.to_owned(),
                    number,
                },
                goal,
            ),
        }
    }
}

/// The thing under the cursor, by every name the view knows for it. An
/// empty field is not known, or not there.
#[derive(Debug, Default, Clone, Copy)]
pub struct Subject<'a> {
    pub pr: Option<PrAt<'a>>,
    pub issue: Option<&'a StoredIssue>,
    /// A path: its repo and the path.
    pub path: Option<(&'a str, &'a str)>,
    /// Who wrote it: a login.
    pub author: Option<&'a str>,
    /// The landed commit it is, or its PR's landings.
    pub landed: Option<&'a LandedRow>,
    pub landing: Option<&'a PrLanding>,
    /// A commit on the default branch that is no landed row here: its
    /// repo, oid and when it landed.
    pub landed_at: Option<(&'a str, &'a str, i64)>,
    /// The merged PRs that hold the commit a line came with (NEX-234 part
    /// 2), their repo, and the number of the one the line came with, when
    /// that is known.
    pub holds: Option<(&'a str, &'a [gic_core::xray::line::CommitPr], Option<u64>)>,
    /// The PR's stored detail, and the issue's stored page.
    pub detail: Option<&'a PrDetailView>,
    pub page: Option<&'a IssuePage>,
}

/// Why an issue row opens no PR, for `d`, `C` and `T` (as landed's rows).
pub fn no_fix(issue: &StoredIssue) -> &'static str {
    match fix_of(issue.record.fixes.as_ref()) {
        Fix::NotRead => "its closing PRs were not read",
        Fix::Unread { .. } => "the PRs that close it were not read",
        Fix::None | Fix::Pr { .. } => "no PR that GitHub links as closing it was read",
    }
}

impl<'a> Subject<'a> {
    /// The cursor is on nothing: the view holds no row.
    pub fn is_empty(&self) -> bool {
        self.pr.is_none()
            && self.issue.is_none()
            && self.path.is_none()
            && self.author.is_none()
            && self.landed.is_none()
            && self.landing.is_none()
            && self.landed_at.is_none()
            && self.holds.is_none()
    }

    /// A row's PR.
    pub fn of_pr(pr: &'a PrSummary) -> Self {
        Self {
            pr: Some(PrAt::Row(pr)),
            author: pr.author_login.as_deref(),
            ..Self::default()
        }
    }

    /// An issue, with the closing PR its row shows (`fix_of`).
    pub fn of_issue(issue: &'a StoredIssue) -> Self {
        let fixes = issue.record.fixes.as_ref();
        let fix = match fix_of(fixes) {
            Fix::Pr { at, .. } => fixes.and_then(|f| f.prs.get(at)),
            _ => None,
        };
        Self {
            pr: fix.map(|p| PrAt::Number(&p.repo.full_name, p.number)),
            issue: Some(issue),
            author: issue.record.author_login.as_deref(),
            ..Self::default()
        }
    }

    /// The landed commits it is or that landed it, newest first.
    pub fn landings(&self) -> impl Iterator<Item = &'a LandedRow> {
        let of_pr = self.landing.into_iter().flat_map(|l| &l.commits);
        self.landed.into_iter().chain(of_pr)
    }

    /// The repo it is in.
    pub fn repo(&self) -> Option<&'a str> {
        let pr = match self.pr {
            Some(PrAt::Row(pr)) => Some(pr.pr_ref.full_name.as_str()),
            Some(PrAt::Number(repo, _)) => Some(repo),
            None => None,
        };
        (self.issue.map(|i| i.record.repo.full_name.as_str()))
            .or(pr)
            .or(self.landed.map(|r| r.repo.as_str()))
            .or(self.landed_at.map(|(r, _, _)| r))
            .or(self.path.map(|(r, _)| r))
    }
}
