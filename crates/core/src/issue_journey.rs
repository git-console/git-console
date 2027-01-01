//! An issue's journey (NEX-423, `docs/specs/issues.md`: the issue view's
//! Journey): from the report to the release that ships its fix, each
//! stage with its time and the wait from the stage before, or why gic
//! does not know it. The issue view draws it as the PR view draws a PR's
//! (NEX-385).
//!
//! Only stored facts count, as in `journey`. The stages:
//! - opened: the issue's creation.
//! - first reply: the first comment of a person who is the repo's owner,
//!   a member or a collaborator, not the reporter (`issues::first_reply`,
//!   the preview's Reply). Only a read that reaches back to the first
//!   comment can name it.
//! - triaged: the first label, assignee or issue type that a person who
//!   is not the reporter set. GitHub lets only people with triage access
//!   or more do that, so the actor is a member of the repo's team; the
//!   reporter's own labels are the issue template's. A bot's never count
//!   (the triage queue's rule). Only a read of the events that reaches
//!   back to the first can name it.
//! - fix opened, merged: the closing PR whose merge decides the ship
//!   (`issues::ship_placed`), else the one the FIX column shows
//!   (`issues::fix_of`): the view, the row, the CLI and MCP name one PR.
//! - CI on the default branch: the landed commit's CI, as the PR's
//!   Journey reads it (NEX-50).
//! - released: the ship the row shows (`StoredIssue::ship`), with the
//!   release's publish time when Landed's landing of the fix has it.
//!   Only a stable release is the release (#927, as a PR's standing,
//!   #904): a prerelease is a stop on the way (`Journey::prerelease`).

use crate::cache::{IssuePage, StoredIssue, StoredIssueDetail};
use crate::issues::{Fix, Reply, Ship, ShipUnknown, Standing};
use crate::landed::{Ci, PrLanding, Release};
use gic_proto::PrState;

/// The stages, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Opened,
    FirstReply,
    Triaged,
    FixOpened,
    Merged,
    CiOnMain,
    Released,
}

/// Where a stage stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// It happened. Its time can still be missing: a release that is a
    /// tag has no publish time.
    Done,
    /// It did not happen, or not yet.
    None,
    /// gic does not know.
    Unknown(Why),
    /// The fix's repo makes no releases.
    NoReleases,
    /// A stored landing reverts the fix's merge: no release holds it.
    Reverted,
    /// The fix stages do not apply: the issue was closed as not planned
    /// or as a duplicate (the PR that links it did not fix it), or its
    /// fix merged while the issue is open (no release is claimed).
    NotClaimed,
}

/// Why a stage is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// No read holds it: the issue's detail or its closing PRs.
    NotRead,
    /// GitHub holds older comments than the read.
    CommentsCut,
    /// GitHub holds older events than the read.
    EventsCut,
    /// GitHub gave no account, or no kind, for who acted first.
    WhoNotKnown,
    /// More PRs link the issue than were read: one not read may be first.
    MoreThanRead,
    /// What Landed holds of the fix's landing (as the PR's Journey).
    Landed(crate::journey::Why),
    /// Why the ship is not known (as the row and the CLI say it).
    Ship(ShipUnknown),
}

impl Why {
    /// The reason in words, for the issue view.
    pub fn words(self) -> &'static str {
        match self {
            Self::NotRead => "not read yet",
            Self::CommentsCut => "older comments not read",
            Self::EventsCut => "older events not read",
            Self::WhoNotKnown => "GitHub gave no account",
            Self::MoreThanRead => "more PRs link it than were read",
            Self::Landed(why) => why.words(),
            Self::Ship(why) => why.words(),
        }
    }
}

/// The time since an earlier stage: the nearest stage before this one,
/// in order, that has a time no later than this one's. A release counts
/// from the merge only, as the PR's Journey does (DORA's lead time).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wait {
    pub from: Kind,
    pub ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stage {
    pub kind: Kind,
    pub state: State,
    pub at_ms: Option<i64>,
    pub wait: Option<Wait>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journey {
    /// In `Kind` order.
    pub stages: Vec<Stage>,
    /// Who replied first: login and `authorAssociation`, verbatim.
    pub reply_by: Option<(String, String)>,
    /// Who triaged first.
    pub triaged_by: Option<String>,
    /// The fix the fix stages follow: its place in the stored fixes.
    pub fix: Option<usize>,
    /// The landed commit's CI on the default branch.
    pub ci: Option<Ci>,
    /// Why CI's stage, `done`, has no time (#663). `None`: it has one, or is
    /// not done.
    pub ci_no_time: Option<crate::landed::NoTime>,
    /// The default branch, once a landed sync learned it.
    pub branch: Option<String>,
    /// The stable release that ships the fix (#927). Its flag, whether it
    /// is a prerelease, is `false`: a prerelease is `prerelease`. In a
    /// repo of prereleases only, the prerelease is the end (#904): the
    /// release, with the flag `true`.
    pub release: Option<(String, bool)>,
    /// The first prerelease that holds the fix before any stable release
    /// (#927): with no stable release yet, the `Released` stage is not
    /// done; with one, it is the stop the fix made on the way. Its tag,
    /// and its publish time when Landed's landing of the fix has it.
    pub prerelease: Option<(String, Option<i64>)>,
    /// When a closed issue closed.
    pub closed_at_ms: Option<i64>,
    /// From the report to the release, when every stage that leads to
    /// the release has its time.
    pub total_ms: Option<i64>,
}

impl Journey {
    pub fn stage(&self, kind: Kind) -> &Stage {
        self.stages
            .iter()
            .find(|s| s.kind == kind)
            .expect("every kind has a stage")
    }

    /// The wait to `at_ms` by the rule of the stage `kind`: for what sits
    /// in a stage's place (a close where no fix merged).
    pub fn wait_before(&self, kind: Kind, at_ms: i64) -> Option<Wait> {
        wait_to(&self.stages, kind, at_ms)
    }
}

fn wait_to(stages: &[Stage], kind: Kind, at: i64) -> Option<Wait> {
    stages
        .iter()
        .rev()
        .filter(|s| s.kind < kind && (kind != Kind::Released || s.kind == Kind::Merged))
        .find_map(|s| s.at_ms.filter(|t| *t <= at).map(|t| (s.kind, t)))
        .map(|(from, t)| Wait { from, ms: at - t })
}

/// The facts the journey is made of.
pub struct Input<'a> {
    pub issue: &'a StoredIssue,
    /// The last detail read: comments and events. `None`: never read.
    pub detail: Option<&'a StoredIssueDetail>,
    /// The landing of the fix that decides the ship (`IssuePage::landing`).
    pub landing: Option<&'a PrLanding>,
    /// The repo's intake label (`IssuePage::intake`); `None`: not known,
    /// and every name of `triage::INTAKE_LABELS` counts as one.
    pub intake: Option<&'a str>,
    pub now_ms: i64,
}

/// The journey of the issue a page shows.
pub fn of_page(page: &IssuePage, now_ms: i64) -> Journey {
    of(&Input {
        issue: &page.issue,
        detail: page.detail.as_ref(),
        landing: page.landing.as_ref(),
        intake: page.intake.as_deref(),
        now_ms,
    })
}

type Said = (State, Option<i64>);

const NOT_READ: Said = (State::Unknown(Why::NotRead), None);
const NONE: Said = (State::None, None);
const NOT_CLAIMED: Said = (State::NotClaimed, None);

fn done(at: Option<i64>) -> Said {
    (State::Done, at)
}

fn unknown(why: Why) -> Said {
    (State::Unknown(why), None)
}

/// The first label, assignee or type set by a person who is not the
/// reporter, among the events of `detail`, oldest first. The intake label
/// is not triage: it puts the issue in the queue (rule 4). cli/cli's
/// `cliAutomation`, a user account, adds `needs-triage` seconds after
/// each report (review of #611).
fn triaged(
    issue: &StoredIssue,
    detail: &StoredIssueDetail,
    intake: Option<&str>,
) -> (Said, Option<String>) {
    let t = &detail.timeline;
    // The read holds the newest events: past a cut, the first is not known.
    if t.total > t.items.len() as u64 {
        return (unknown(Why::EventsCut), None);
    }
    let reporter = issue.record.author_login.as_deref();
    let is_intake = |label: &str| match intake {
        Some(own) => crate::triage::same_label(label, own),
        None => crate::triage::INTAKE_LABELS
            .iter()
            .any(|known| crate::triage::same_label(label, known)),
    };
    for item in &t.items {
        if !matches!(item.kind.as_str(), "labeled" | "assigned" | "typed") {
            continue;
        }
        if item.kind == "labeled" && item.subject.as_deref().is_some_and(is_intake) {
            continue;
        }
        let Some(actor) = &item.actor else {
            return (unknown(Why::WhoNotKnown), None);
        };
        match actor.kind {
            gic_proto::AuthorKind::Bot => continue,
            gic_proto::AuthorKind::Unknown => return (unknown(Why::WhoNotKnown), None),
            _ if Some(actor.login.as_str()) == reporter => continue,
            _ => return (done(Some(item.at_ms)), Some(actor.login.clone())),
        }
    }
    (NONE, None)
}

pub fn of(input: &Input<'_>) -> Journey {
    let issue = input.issue;
    let r = &issue.record;
    let standing = issue.standing();

    // The first member reply, as the preview's Reply.
    let mut reply_by = None;
    let reply = match input.detail {
        None => NOT_READ,
        Some(d) => match crate::issues::first_reply(r, d) {
            Reply::First {
                login,
                association,
                at_ms,
                ..
            } => {
                reply_by = Some((login, association));
                done(Some(at_ms))
            }
            Reply::None => NONE,
            Reply::NotKnown if d.older || d.comments_total > d.comments.len() as u64 => {
                unknown(Why::CommentsCut)
            }
            Reply::NotKnown => unknown(Why::WhoNotKnown),
        },
    };
    let (triage, triaged_by) = match input.detail {
        None => (NOT_READ, None),
        Some(d) => triaged(issue, d, input.intake),
    };

    // The fix: the PR whose merge decides the ship, else the one the
    // FIX column shows. A PR that links an issue closed as not planned
    // or as a duplicate did not fix it.
    let not_fixed = matches!(standing, Standing::NotPlanned | Standing::Duplicate);
    let fixes = r.fixes.as_ref();
    let fix = match crate::issues::fix_of(fixes) {
        Fix::Pr { at, sure: true, .. } => Some(IssuePage::decided_by(issue).unwrap_or(at)),
        _ => None,
    };
    let pr = fix.and_then(|at| fixes?.prs.get(at));
    let (opened, merged) = match (crate::issues::fix_of(fixes), pr) {
        _ if not_fixed => (NOT_CLAIMED, NOT_CLAIMED),
        (Fix::NotRead, _) => (NOT_READ, NOT_READ),
        (Fix::None, _) => (NONE, NONE),
        (_, Some(pr)) => (
            done(Some(pr.created_at_ms)),
            match pr.merged_at_ms {
                Some(at) if pr.state == PrState::Merged => done(Some(at)),
                _ => NONE,
            },
        ),
        _ => (unknown(Why::MoreThanRead), unknown(Why::MoreThanRead)),
    };
    let fix_merged = merged.0 == State::Done;

    // CI on the default branch, from the fix's landing (as the PR's).
    let tip = input.landing.and_then(|l| l.commits.first());
    let mut ci = None;
    let mut ci_no_time = None;
    let ci_stage = match (fix_merged && !not_fixed, input.landing) {
        (false, _) => NONE,
        (true, None) => NOT_READ,
        (true, Some(l)) => match tip {
            None if !l.synced => unknown(Why::Landed(crate::journey::Why::NotSynced)),
            None => unknown(Why::Landed(crate::journey::Why::NotLanded)),
            Some(tip) => {
                let now = tip.ci_at(input.now_ms);
                ci = Some(now);
                match now {
                    Ci::Pass | Ci::Fail | Ci::Cancelled => {
                        ci_no_time = tip.no_time(input.now_ms);
                        done(tip.timing_at(input.now_ms).ended_at_ms)
                    }
                    Ci::Running | Ci::Waiting | Ci::Pending | Ci::NoRuns => NONE,
                    Ci::Unknown => unknown(Why::Landed(crate::journey::Why::LandedUnknown)),
                }
            }
        },
    };

    // The release: the ship the row shows, never a second placement. A
    // publish time only from a landing placed in the same release: a tag
    // has none. The stable one by the landing's stable placement (#927).
    let stable_at = |name: &str| {
        tip.and_then(|tip| match tip.stable_release() {
            Release::Tag { name: n, .. } if n == name => {
                tip.stable_after_ms().map(|after| tip.landed_at_ms + after)
            }
            _ => None,
        })
    };
    let pre_at = |name: &str| {
        tip.and_then(|tip| match &tip.release {
            Release::Tag {
                name: n,
                prerelease: true,
            } if n == name => tip.released_after_ms.map(|after| tip.landed_at_ms + after),
            _ => None,
        })
    };
    let mut release = None;
    let mut prerelease = None;
    let released = match &issue.ship {
        _ if not_fixed => NOT_CLAIMED,
        // A repo of prereleases only: the prerelease is the end, as a
        // PR's standing says (#904, review of #944).
        Ship::In {
            release: name,
            prerelease: true,
            only_prereleases: true,
            ..
        } => {
            release = Some((name.clone(), true));
            done(pre_at(name.as_str()))
        }
        // In a prerelease, no stable yet: on the way (#927). Reverted
        // before any stable release: none will hold it, and the revert
        // decides (review of #944).
        Ship::In {
            release: name,
            prerelease: true,
            reverted_by,
            ..
        } => {
            prerelease = Some((name.clone(), pre_at(name.as_str())));
            match reverted_by {
                Some(_) => (State::Reverted, None),
                None => NONE,
            }
        }
        Ship::In { release: name, .. } => {
            release = Some((name.clone(), false));
            // The stop it made on the way: the landing's first release,
            // when that is a prerelease.
            prerelease = tip.and_then(|tip| match &tip.release {
                Release::Tag {
                    name: n,
                    prerelease: true,
                } if n != name => Some((n.clone(), pre_at(n.as_str()))),
                _ => None,
            });
            done(stable_at(name.as_str()))
        }
        Ship::NotReleased => NONE,
        Ship::NoReleases => (State::NoReleases, None),
        Ship::Reverted => (State::Reverted, None),
        Ship::MergedOpen => NOT_CLAIMED,
        Ship::NoFix | Ship::NotMerged => NONE,
        Ship::Unknown(why) => unknown(Why::Ship(*why)),
    };

    let parts = [
        (Kind::Opened, done(Some(r.created_at_ms))),
        (Kind::FirstReply, reply),
        (Kind::Triaged, triage),
        (Kind::FixOpened, opened),
        (Kind::Merged, merged),
        (Kind::CiOnMain, ci_stage),
        (Kind::Released, released),
    ];
    let mut stages: Vec<Stage> = Vec::with_capacity(parts.len());
    for (kind, (state, at_ms)) in parts {
        let wait = at_ms.and_then(|at| wait_to(&stages, kind, at));
        stages.push(Stage {
            kind,
            state,
            at_ms,
            wait,
        });
    }
    // Report to release: only when the chain to it is whole.
    let total_ms = stages
        .iter()
        .find(|s| s.kind == Kind::Released && s.state == State::Done)
        .and_then(|s| s.at_ms)
        .filter(|_| {
            stages
                .iter()
                .filter(|s| matches!(s.kind, Kind::FixOpened | Kind::Merged))
                .all(|s| s.state == State::Done && s.at_ms.is_some())
        })
        .map(|at| at - r.created_at_ms)
        .filter(|ms| *ms >= 0);
    Journey {
        stages,
        reply_by,
        triaged_by,
        fix: fix.filter(|_| !not_fixed),
        ci,
        ci_no_time,
        branch: input.landing.and_then(|l| l.branch.clone()),
        release,
        prerelease,
        closed_at_ms: r
            .closed_at_ms
            .filter(|_| r.state == gic_proto::IssueState::Closed),
        total_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{RepoRecord, StoredIssue, StoredIssueDetail};
    use crate::issues::{
        Actor, FixPr, Fixes, IssueComment, IssueLinkRepo, IssueRecord, StateReason, Timeline,
        TimelineItem,
    };
    use gic_proto::{AuthorKind, IssueId, IssueState};

    const H: i64 = 3_600_000;

    fn issue() -> StoredIssue {
        let repo = RepoRecord {
            db_id: 7,
            node_id: "R_7".into(),
            full_name: "o/r".into(),
            is_private: false,
        };
        StoredIssue {
            id: IssueId {
                host: gic_proto::Host::github_com(),
                repo_db_id: 7,
                number: 1,
            },
            record: IssueRecord {
                repo,
                number: 1,
                node_id: "I_1".into(),
                title: "t".into(),
                body: None,
                state: IssueState::Open,
                state_reason: None,
                state_reason_known: true,
                issue_type: Some(None),
                status: None,
                fields: Some(crate::issues::IssueFields::default()),
                author_login: Some("reporter".into()),
                author_kind: AuthorKind::User,
                author_association: "NONE".into(),
                labels: Vec::new(),
                labels_total: 0,
                assignees: Vec::new(),
                assignees_total: 0,
                comments_total: Some(0),
                thumbs_up: Some(0),
                sub_issues: None,
                dependencies: None,
                parent: Some(None),
                duplicate_of: Some(None),
                created_at_ms: 0,
                updated_at_ms: 0,
                host_updated_at: "2026-11-01T00:00:00Z".into(),
                closed_at_ms: None,
                fixes: Some(Fixes {
                    total: 0,
                    prs: Vec::new(),
                }),
                closer: None,
            },
            fetched_at_ms: 0,
            fixes_at_ms: Some(0),
            moved_to: None,
            ship: Ship::NoFix,
            ship_at: None,
            state_read: None,
        }
    }

    fn comment(login: &str, kind: AuthorKind, assoc: &str, at: i64) -> IssueComment {
        IssueComment {
            node_id: format!("C_{at}"),
            author_login: Some(login.into()),
            author_kind: kind,
            author_association: assoc.into(),
            body: "b".into(),
            created_at_ms: at,
            updated_at_ms: at,
            is_minimized: false,
            minimized_reason: None,
        }
    }

    fn event(kind: &str, who: Option<(&str, AuthorKind)>, at: i64) -> TimelineItem {
        TimelineItem {
            kind: kind.into(),
            at_ms: at,
            actor: who.map(|(login, kind)| Actor {
                login: login.into(),
                kind,
            }),
            subject: Some("bug".into()),
        }
    }

    fn detail(comments: Vec<IssueComment>, events: Vec<TimelineItem>) -> StoredIssueDetail {
        StoredIssueDetail {
            fetched_at_ms: 100 * H,
            issue_updated_ms: None,
            comments_total: comments.len() as u64,
            comments,
            older: false,
            timeline: Timeline {
                total: events.len() as u64,
                items: events,
            },
        }
    }

    fn merged_fix(merged_at: i64) -> FixPr {
        FixPr {
            node_id: "PR_9".into(),
            repo: IssueLinkRepo {
                db_id: 7,
                full_name: "o/r".into(),
            },
            number: 9,
            title: Some("Fix it".into()),
            state: PrState::Merged,
            is_draft: false,
            created_at_ms: 10 * H,
            merged_at_ms: Some(merged_at),
            merge_oid: Some("a".repeat(40)),
            review_decision: None,
            review_known: true,
            ci_state: None,
            ci_known: true,
            row: None,
            head_oid: None,
            author_login: Some("dev".into()),
            author_kind: AuthorKind::User,
        }
    }

    fn landing(ci: Ci, ended: i64, release: Release, after: Option<i64>) -> PrLanding {
        PrLanding {
            commits: vec![crate::landed::LandedRow {
                closes: Vec::new(),
                followed: None,
                reverted_at_ms: None,
                repo_db_id: 7,
                mapped_seq: 1,
                new: false,
                seq: Some(1),
                rewritten: false,
                released_after_ms: after,
                fetched_at_ms: 0,
                repo: "o/r".into(),
                oid: "a".repeat(40),
                headline: "h".into(),
                author_login: None,
                landed_at_ms: 12 * H,
                kind: "pr_merge".into(),
                actor_login: None,
                position: 0,
                pr: crate::landed::PrLink::Pr(9),
                ci,
                failed: vec![],
                release,
                red: vec![],
                reverts: crate::landed::RevertLink::None,
                reverts_also: Vec::new(),
                reverted_by: crate::landed::RevertLink::None,
                revert: crate::landed::RevertState::None,
                retention: crate::ci::Retention { days: Some(90) },
                pr_facts: None,
                size: None,
                ci_on: None,
                cancelled: vec![],
                checks: Vec::new(),
                passed_on_retry: vec![],
                retry_not_known: false,
                timing: crate::landed::CiTiming {
                    took_ms: Some(H),
                    queued_ms: None,
                    ended_at_ms: Some(ended),
                    failed_at_ms: None,
                    actions: crate::landed::Actions::Green,
                },
                failed_checks: Vec::new(),
                stable: None,
            }],
            branch: Some("main".into()),
            synced: true,
            ..Default::default()
        }
    }

    fn journey(i: &StoredIssue, d: Option<&StoredIssueDetail>, l: Option<&PrLanding>) -> Journey {
        of(&Input {
            issue: i,
            detail: d,
            landing: l,
            intake: None,
            now_ms: 200 * H,
        })
    }

    /// No detail read: the reply and the triage are not known, never
    /// "none"; an issue no PR links has no fix stages.
    #[test]
    fn a_journey_before_the_detail_says_not_read() {
        let i = issue();
        let j = journey(&i, None, None);
        assert_eq!(j.stage(Kind::Opened).state, State::Done);
        assert_eq!(
            j.stage(Kind::FirstReply).state,
            State::Unknown(Why::NotRead)
        );
        assert_eq!(j.stage(Kind::Triaged).state, State::Unknown(Why::NotRead));
        assert_eq!(j.stage(Kind::FixOpened).state, State::None);
        assert_eq!(j.stage(Kind::Released).state, State::None);
        assert_eq!(j.total_ms, None);
        let mut unread = issue();
        unread.record.fixes = None;
        unread.ship = Ship::Unknown(ShipUnknown::NotRead);
        let j = journey(&unread, None, None);
        assert_eq!(j.stage(Kind::FixOpened).state, State::Unknown(Why::NotRead));
        assert_eq!(
            j.stage(Kind::Released).state,
            State::Unknown(Why::Ship(ShipUnknown::NotRead))
        );
    }

    /// The first member reply is a person who is not the reporter, and
    /// only a read that reaches back to the first comment names it: with
    /// 11 comments and the newest 10 read, it is not known (the triage
    /// review's pitfall).
    #[test]
    fn the_first_reply_needs_every_comment() {
        let i = issue();
        let comments = vec![
            comment("bot", AuthorKind::Bot, "MEMBER", H),
            comment("reporter", AuthorKind::User, "OWNER", 2 * H),
            comment("lena", AuthorKind::User, "MEMBER", 3 * H),
        ];
        let d = detail(comments.clone(), Vec::new());
        let j = journey(&i, Some(&d), None);
        let reply = j.stage(Kind::FirstReply);
        assert_eq!((reply.state, reply.at_ms), (State::Done, Some(3 * H)));
        assert_eq!(
            reply.wait,
            Some(Wait {
                from: Kind::Opened,
                ms: 3 * H
            })
        );
        assert_eq!(j.reply_by, Some(("lena".into(), "MEMBER".into())));
        // 11 on GitHub, 10 read: lena may not be first.
        let mut cut = d.clone();
        cut.comments_total = 11;
        let j = journey(&i, Some(&cut), None);
        assert_eq!(
            j.stage(Kind::FirstReply).state,
            State::Unknown(Why::CommentsCut)
        );
        assert_eq!(j.reply_by, None);
        let mut older = d.clone();
        older.older = true;
        let j = journey(&i, Some(&older), None);
        assert_eq!(
            j.stage(Kind::FirstReply).state,
            State::Unknown(Why::CommentsCut)
        );
        // Every comment read, none by a member: none, not unknown.
        let d = detail(comments[..2].to_vec(), Vec::new());
        assert_eq!(
            journey(&i, Some(&d), None).stage(Kind::FirstReply).state,
            State::None
        );
    }

    /// Triage is the first label, assignee or type set by a person who is
    /// not the reporter: a template's label (the reporter's) and a bot's
    /// do not count; past a cut of the events it is not known.
    #[test]
    fn triage_is_the_first_label_by_someone_else() {
        let i = issue();
        let events = vec![
            event("labeled", Some(("reporter", AuthorKind::User)), 0),
            event("labeled", Some(("triage-bot", AuthorKind::Bot)), H),
            event("closed", Some(("max", AuthorKind::User)), 2 * H),
            event("assigned", Some(("max", AuthorKind::User)), 5 * H),
            event("labeled", Some(("lena", AuthorKind::User)), 6 * H),
        ];
        let comments = vec![comment("lena", AuthorKind::User, "MEMBER", 3 * H)];
        let d = detail(comments, events.clone());
        let j = journey(&i, Some(&d), None);
        let t = j.stage(Kind::Triaged);
        assert_eq!((t.state, t.at_ms), (State::Done, Some(5 * H)));
        // From the reply, the stage before it.
        assert_eq!(
            t.wait,
            Some(Wait {
                from: Kind::FirstReply,
                ms: 2 * H
            })
        );
        assert_eq!(j.triaged_by.as_deref(), Some("max"));
        let mut cut = d.clone();
        cut.timeline.total = 120;
        assert_eq!(
            journey(&i, Some(&cut), None).stage(Kind::Triaged).state,
            State::Unknown(Why::EventsCut)
        );
        // An actor GitHub gave no account for: not known.
        let ghost = detail(
            Vec::new(),
            vec![
                event("labeled", None, H),
                event("labeled", Some(("lena", AuthorKind::User)), 2 * H),
            ],
        );
        assert_eq!(
            journey(&i, Some(&ghost), None).stage(Kind::Triaged).state,
            State::Unknown(Why::WhoNotKnown)
        );
        let none = detail(Vec::new(), events[..3].to_vec());
        assert_eq!(
            journey(&i, Some(&none), None).stage(Kind::Triaged).state,
            State::None
        );
    }

    /// Review of #611, cut from cli/cli#10093's timeline (2026-11-17):
    /// `cliAutomation`, a user account, added `needs-triage` 11 s after
    /// the report; williammartin triaged it 16 h later. The intake label
    /// puts the issue in the queue: adding it is not triage. Without the
    /// repo's label every known intake name counts; with it, only it.
    #[test]
    fn adding_the_intake_label_is_not_triage() {
        let mut i = issue();
        i.record.author_login = Some("andyfeller".into());
        let opened = 1_734_381_501_000; // 2024-12-16T20:38:21Z
        i.record.created_at_ms = opened;
        let label = |who: &str, name: &str, at: i64| TimelineItem {
            subject: Some(name.into()),
            ..event("labeled", Some((who, AuthorKind::User)), at)
        };
        let triaged_at = 1_734_440_798_000; // 2024-12-17T13:06:38Z
        let d = detail(
            Vec::new(),
            vec![
                label("andyfeller", "enhancement", opened),
                label("cliAutomation", "needs-triage", opened + 11_000),
                label("williammartin", "more-info-needed", triaged_at),
                label("williammartin", "gh-pr", triaged_at),
            ],
        );
        let with = |intake| {
            of(&Input {
                issue: &i,
                detail: Some(&d),
                landing: None,
                intake,
                now_ms: 200 * H,
            })
        };
        for intake in [None, Some("needs-triage"), Some("Needs-Triage")] {
            let j = with(intake);
            let t = j.stage(Kind::Triaged);
            assert_eq!(
                (t.state, t.at_ms, j.triaged_by.as_deref()),
                (State::Done, Some(triaged_at), Some("williammartin")),
                "{intake:?}"
            );
        }
        // The repo's intake label is another: `needs-triage` is a label
        // a person set.
        let j = with(Some("triage"));
        assert_eq!(j.triaged_by.as_deref(), Some("cliAutomation"));
    }

    /// #927: a prerelease is a stop on the way, as a PR's standing says
    /// (#904). A fix only in one is not released: the stage waits, and
    /// the prerelease is named with its time. Once a stable release holds
    /// it, that is the release, at its own time, and the prerelease is
    /// the stop it made.
    #[test]
    fn a_prerelease_is_a_stop_on_the_way() {
        use crate::landed::{RevertState, Stable};
        let mut i = issue();
        i.record.state = IssueState::Closed;
        i.record.state_reason = Some(StateReason::Completed);
        i.record.closed_at_ms = Some(11 * H);
        i.record.fixes = Some(Fixes {
            total: 1,
            prs: vec![merged_fix(11 * H)],
        });
        i.ship_at = Some(0);
        let shipped = |release: &str, prerelease: bool| Ship::In {
            release: release.into(),
            prerelease,
            reverted_by: None,
            reverted_unknown: false,
            only_prereleases: false,
        };
        let rc = Release::Tag {
            name: "v2.0.0-rc.1".into(),
            prerelease: true,
        };
        let stable = |release: Release, after: Option<i64>| {
            Some(Box::new(Stable {
                release,
                revert: RevertState::None,
                released_after_ms: after,
                only_prereleases: false,
            }))
        };
        // In the prerelease only: published 24 h after the landing.
        i.ship = shipped("v2.0.0-rc.1", true);
        let mut l = landing(Ci::Pass, 12 * H + 1_800_000, rc, Some(24 * H));
        l.commits[0].stable = stable(Release::NotYet, None);
        let j = journey(&i, None, Some(&l));
        let released = j.stage(Kind::Released);
        assert_eq!((released.state, released.at_ms), (State::None, None));
        assert_eq!(j.release, None);
        assert_eq!(j.prerelease, Some(("v2.0.0-rc.1".into(), Some(36 * H))));
        assert_eq!(j.total_ms, None);
        // Then a stable release holds it, 60 h after the landing.
        i.ship = shipped("v2.0.0", false);
        let v2 = Release::Tag {
            name: "v2.0.0".into(),
            prerelease: false,
        };
        l.commits[0].stable = stable(v2, Some(60 * H));
        let j = journey(&i, None, Some(&l));
        let released = j.stage(Kind::Released);
        assert_eq!(
            (released.state, released.at_ms),
            (State::Done, Some(72 * H))
        );
        assert_eq!(j.release, Some(("v2.0.0".into(), false)));
        assert_eq!(j.prerelease, Some(("v2.0.0-rc.1".into(), Some(36 * H))));
        assert_eq!(j.total_ms, Some(72 * H));
        // Review of #944: a repo of prereleases only. The prerelease is
        // the end: the stage is done at its publish time.
        let in_rc = |reverted_by, only_prereleases| Ship::In {
            release: "v2.0.0-rc.1".into(),
            prerelease: true,
            reverted_by,
            reverted_unknown: false,
            only_prereleases,
        };
        i.ship = in_rc(None, true);
        l.commits[0].stable = Some(Box::new(Stable {
            release: Release::NoReleases,
            revert: RevertState::None,
            released_after_ms: None,
            only_prereleases: true,
        }));
        let j = journey(&i, None, Some(&l));
        let released = j.stage(Kind::Released);
        assert_eq!(
            (released.state, released.at_ms),
            (State::Done, Some(36 * H))
        );
        assert_eq!(j.release, Some(("v2.0.0-rc.1".into(), true)));
        assert_eq!(j.prerelease, None);
        assert_eq!(j.total_ms, Some(36 * H));
        // Reverted after the prerelease, before any stable release: the
        // revert decides, never "no stable yet".
        let by = ("f".repeat(40), crate::landed::PrLink::Pr(9));
        i.ship = in_rc(Some(by), false);
        let j = journey(&i, None, Some(&l));
        assert_eq!(j.stage(Kind::Released).state, State::Reverted);
        assert_eq!(j.release, None);
    }

    /// A fixed and released issue: each stage with its wait, the release
    /// from the merge, and report to release.
    #[test]
    fn a_released_fix_has_every_stage() {
        let mut i = issue();
        i.record.state = IssueState::Closed;
        i.record.state_reason = Some(StateReason::Completed);
        i.record.closed_at_ms = Some(11 * H);
        i.record.fixes = Some(Fixes {
            total: 1,
            prs: vec![merged_fix(11 * H)],
        });
        i.ship = Ship::In {
            release: "v1.2.0".into(),
            prerelease: false,
            reverted_by: None,
            reverted_unknown: false,
            only_prereleases: false,
        };
        i.ship_at = Some(0);
        let l = landing(
            Ci::Pass,
            12 * H + 1_800_000,
            Release::Tag {
                name: "v1.2.0".into(),
                prerelease: false,
            },
            Some(36 * H),
        );
        let d = detail(Vec::new(), Vec::new());
        let j = journey(&i, Some(&d), Some(&l));
        let at = |k| j.stage(k).at_ms;
        assert_eq!(at(Kind::FixOpened), Some(10 * H));
        assert_eq!(at(Kind::Merged), Some(11 * H));
        assert_eq!(j.stage(Kind::CiOnMain).state, State::Done);
        assert_eq!(j.ci, Some(Ci::Pass));
        // Released 36 h after it landed at 12 h; its wait from the merge.
        assert_eq!(at(Kind::Released), Some(48 * H));
        assert_eq!(
            j.stage(Kind::Released).wait,
            Some(Wait {
                from: Kind::Merged,
                ms: 37 * H
            })
        );
        assert_eq!(j.release, Some(("v1.2.0".into(), false)));
        assert_eq!(j.total_ms, Some(48 * H));
        assert_eq!(j.fix, Some(0));
        // A landing placed in another release gives no time: the ship
        // decides the name, the time stays not known.
        let other = landing(
            Ci::Pass,
            13 * H,
            Release::Tag {
                name: "v1.1.9".into(),
                prerelease: false,
            },
            Some(H),
        );
        let j = journey(&i, Some(&d), Some(&other));
        assert_eq!(j.stage(Kind::Released).state, State::Done);
        assert_eq!(j.stage(Kind::Released).at_ms, None);
        assert_eq!(j.total_ms, None);
    }

    /// The release stage is the row's ship: reverted, not claimed for an
    /// open issue or one closed as not planned, not known with the ship's
    /// reason; and more PRs than read make the fix not known.
    #[test]
    fn the_release_follows_the_ship() {
        let mut i = issue();
        i.record.fixes = Some(Fixes {
            total: 1,
            prs: vec![merged_fix(11 * H)],
        });
        i.ship = Ship::MergedOpen;
        let j = journey(&i, None, None);
        assert_eq!(j.stage(Kind::Merged).state, State::Done);
        assert_eq!(j.stage(Kind::Released).state, State::NotClaimed);
        // Merged, and Landed holds no landing yet: CI not read.
        assert_eq!(j.stage(Kind::CiOnMain).state, State::Unknown(Why::NotRead));
        i.record.state = IssueState::Closed;
        i.record.state_reason = Some(StateReason::Completed);
        i.record.closed_at_ms = Some(12 * H);
        i.ship = Ship::Reverted;
        assert_eq!(
            journey(&i, None, None).stage(Kind::Released).state,
            State::Reverted
        );
        i.ship = Ship::Unknown(ShipUnknown::NotPlaced);
        let unsynced = PrLanding {
            commits: Vec::new(),
            branch: None,
            synced: false,
            ..Default::default()
        };
        let j = journey(&i, None, Some(&unsynced));
        assert_eq!(
            j.stage(Kind::Released).state,
            State::Unknown(Why::Ship(ShipUnknown::NotPlaced))
        );
        assert_eq!(
            j.stage(Kind::CiOnMain).state,
            State::Unknown(Why::Landed(crate::journey::Why::NotSynced))
        );
        i.record.state_reason = Some(StateReason::NotPlanned);
        let j = journey(&i, None, None);
        for k in [Kind::FixOpened, Kind::Merged, Kind::Released] {
            assert_eq!(j.stage(k).state, State::NotClaimed, "{k:?}");
        }
        assert_eq!(j.fix, None);
        // GitHub links 3 PRs, gic read 1 that did not merge.
        let mut more = issue();
        let mut open = merged_fix(0);
        open.state = PrState::Open;
        open.merged_at_ms = None;
        open.merge_oid = None;
        more.record.fixes = Some(Fixes {
            total: 3,
            prs: vec![open],
        });
        more.ship = Ship::Unknown(ShipUnknown::MoreThanRead);
        let j = journey(&more, None, None);
        assert_eq!(
            j.stage(Kind::FixOpened).state,
            State::Unknown(Why::MoreThanRead)
        );
        assert_eq!(j.fix, None);
    }
}
