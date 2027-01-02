//! `gic demo` (ADR 0038): the app on demo data, with no token.
//!
//! A scripted session takes the place of the real one. It answers each
//! request of the front-end from [`world`], a fictional org, as the
//! real session answers from the cache. It holds no provider, no cache
//! and no file: it cannot reach a host, and it stores nothing. The
//! films' takes (`docs/demo/README.md`) read the same world through the
//! same answers.
//!
//! What the world does not hold gets its failure answer with
//! [`NOT_HELD`], never an empty result: an empty list would say
//! "nothing there".

mod changes;
mod issues;
mod triage;
pub mod world;

use std::collections::BTreeSet;
use std::sync::Arc;

use tokio::sync::mpsc;

use crate::ci_log::LogRows;
use crate::diff::order::Order;
use crate::diff::rows::DiffRows;
use crate::grammar::{IssueTarget, PrTarget};
use crate::issues::Tab;
use crate::scope::{Active, RowsOf};
use crate::session::{Command, Section, Update};
use crate::xray::line::Part;
use gic_proto::{IssueId, PrId};
use world::Time;

/// On every screen of the demo, in the header.
pub const MARK: &str = "demo data";
/// What a write says in the demo once its dialog is answered with `y`,
/// and a write key that has no dialog here.
pub const NO_WRITE: &str = "demo data: nothing is sent";
/// The text of a write in the demo: no editor starts there.
pub const EXAMPLE_TEXT: &str = "An example: with your account, your editor opens for this text.";
/// What a request says that the demo's world does not hold. Some views put
/// their own words before it ("cannot read the log: …"): it says that
/// nothing is broken.
pub const NOT_HELD: &str = "this part is not in the demo";
/// What a setting says that the demo does not keep.
pub const NOT_SAVED: &str = "demo data: nothing is saved";

/// Text the demo must never show, in lower case: the founder's login,
/// and a link to GitHub. The account's label (`<viewer>@github.com`)
/// has no slash. The takes check each frame against it, and the tests
/// each answer of the world.
pub const DENIED: [&str; 2] = ["torben", "github.com/"];

/// The one query the world holds hits for.
const QUERY: &str = "lock";

/// The account the demo shows: a login that is no GitHub account.
pub fn account() -> String {
    format!("{}@github.com", world::ME)
}

/// The sections of the demo's list, in the order of [`Demo::start`].
pub fn sections() -> Vec<Section> {
    Section::defaults()
}

/// What the demo says to one request.
#[derive(Debug)]
pub struct Answer {
    pub updates: Vec<Update>,
    /// The world holds what was asked. `false`: the updates say that it
    /// does not, or that the demo sends or saves nothing.
    pub held: bool,
}

impl Answer {
    fn of(updates: Vec<Update>) -> Self {
        Self {
            updates,
            held: true,
        }
    }

    fn one(update: Update) -> Self {
        Self::of(vec![update])
    }

    fn none() -> Self {
        Self::of(Vec::new())
    }

    fn not_held(update: Update) -> Self {
        Self {
            updates: vec![update],
            held: false,
        }
    }
}

/// How often the session reads its world again: the real session's
/// shortest poll (`schedule::DETAIL_FOCUSED`). A view calls its data
/// stale after two missed polls.
pub const POLL: std::time::Duration = std::time::Duration::from_secs(15);

/// The demo's session state: the world's time, and what the user did
/// that the views show again. Nothing of it leaves the process.
#[derive(Debug, Clone)]
pub struct Demo {
    /// When the run started, which the events count back from, and when
    /// the world was read last.
    now: Time,
    /// The PRs snoozed in `:next`, by number.
    snoozed: BTreeSet<u64>,
    /// What is followed by choice, and mutes (NEX-438): kept for this run
    /// only, as the snoozes.
    follows: crate::follows::Choices,
    /// The issues of `:next` snoozed, each at its fingerprint.
    snoozed_issues: crate::next::snooze::Snoozes,
    /// What the user decided in the Triage tab.
    decisions: triage::Decisions,
    /// The scope the feeds, the board and a search read under (`S`).
    scope: Active,
    /// The order the user reads diffs in (`O`).
    order: Order,
    /// The views the user left with a visit (`IssueOpened::left`).
    left: u64,
    /// The section on screen.
    shown: usize,
    /// What the views on screen read last, each read again by `poll`:
    /// the open PR, the preview, a landing's runs, a PR's history, and
    /// the issue tab, its preview and the open issue, and whether the
    /// queue and the board were asked for.
    open: Option<Command>,
    preview: Option<Command>,
    runs: Option<Command>,
    xray: Option<Command>,
    issue_tab: Option<usize>,
    issue_preview: Option<IssueId>,
    issue: Option<IssueTarget>,
    next: bool,
    board: bool,
}

impl Demo {
    /// For the films: the world at a fixed moment.
    pub fn film(now_ms: i64) -> Self {
        Self::new(Time::film(second(now_ms)))
    }

    /// For `gic demo`: the world as read at `now_ms`.
    pub fn live(now_ms: i64) -> Self {
        Self::new(Time::live(second(now_ms)))
    }

    fn new(now: Time) -> Self {
        Self {
            now,
            snoozed: world::SNOOZED.into_iter().collect(),
            follows: world::follows(),
            snoozed_issues: Default::default(),
            decisions: Default::default(),
            scope: Active::Off,
            order: world::ORDER,
            left: 0,
            shown: 0,
            open: None,
            preview: None,
            runs: None,
            xray: None,
            issue_tab: None,
            issue_preview: None,
            issue: None,
            next: false,
            board: false,
        }
    }

    /// Read the world again as it is at `now_ms`, as the real session
    /// polls the host: the section, and what the views on screen read
    /// last. Nothing changed in the world, so only the times of the
    /// reads do: an event that moved would be `new` on screen (#994).
    pub fn poll(&mut self, now_ms: i64) -> Vec<Update> {
        self.now = self.now.at(second(now_ms));
        let mut updates = self.section();
        updates.push(self.followed());
        // An open feed reads again.
        updates.push(Update::EventsChanged);
        let again = [
            self.open.clone(),
            self.preview.clone(),
            self.runs.clone(),
            self.xray.clone(),
            self.next.then_some(Command::Next { sync: false }),
            self.board.then_some(Command::CiBoard),
        ];
        for command in again.into_iter().flatten() {
            updates.extend(self.answer(command, now_ms).updates);
        }
        if let Some(tab) = self.issue_tab {
            updates.extend(self.issue_tab(tab));
        }
        updates.extend(self.issue_preview.iter().map(|id| self.issue_preview(id)));
        if let Some(target) = &self.issue {
            updates.extend(self.issue_page(target).updates);
        }
        updates
    }

    /// What is followed, and where each stands (NEX-438): people meet
    /// Follow first here.
    fn followed(&self) -> Update {
        Update::Followed(Arc::new(world::followed(self.now, &self.follows)))
    }

    /// What the session sends before any request: the account, an empty
    /// history, the first section and every section's size, and what is
    /// followed.
    pub fn start(&self) -> Vec<Update> {
        let mut updates = vec![
            Update::Account {
                label: account(),
                previous: None,
            },
            Update::History(Vec::new()),
        ];
        updates.extend(self.section());
        updates.push(self.followed());
        updates
    }

    fn section(&self) -> Vec<Update> {
        let views = world::sections(self.now);
        let sizes = views
            .iter()
            .map(|v| crate::cache::SectionSize {
                key: v.key.clone(),
                sync: v.sync.clone(),
                rows_of: rows_of((v.prs.iter()).map(|p| {
                    (
                        &p.pr_ref.full_name,
                        &p.author_login,
                        p.author_kind,
                        &p.labels,
                    )
                })),
            })
            .collect();
        let mut updates = Vec::new();
        updates.extend(views.into_iter().nth(self.shown).map(Update::Section));
        updates.push(Update::SectionSizes(sizes));
        updates
    }

    fn next(&self) -> Update {
        Update::Next {
            shown: Arc::new(world::next(
                self.now,
                &self.snoozed,
                &self.snoozed_issues,
                &self.follows,
            )),
            syncing: false,
            problem: None,
        }
    }

    /// The census of my PRs of the last `days` (NEX-440).
    fn shipped(&self, days: u32) -> Update {
        Update::Shipped {
            census: Some(Arc::new(world::census(self.now, days))),
            days,
            syncing: false,
            problem: None,
        }
    }

    /// A tab of the issues view, with every tab's size. After the default
    /// tabs comes Triage, as in a session with no config. Its queue comes
    /// with each tab: the demo has it read, so its tab counts at once.
    fn issue_tab(&self, index: usize) -> Vec<Update> {
        let tabs = issues::tabs(self.now);
        let mut sizes: Vec<_> = tabs
            .iter()
            .map(|(tab, view)| crate::cache::IssueTabSize {
                key: tab.key.clone(),
                sync: view.sync.clone(),
                rows_of: rows_of((view.issues.iter()).map(|i| {
                    let r = &i.record;
                    (&r.repo.full_name, &r.author_login, r.author_kind, &r.labels)
                })),
            })
            .collect();
        // No search lists the Triage tab's rows: its count is its queue's.
        sizes.push(crate::cache::IssueTabSize {
            key: crate::triage::TAB_KEY.into(),
            sync: Some(world::synced(self.now)),
            rows_of: Vec::new(),
        });
        let sizes = Update::IssueTabSizes(sizes);
        match tabs.into_iter().nth(index) {
            Some((tab, view)) => {
                let view = Arc::new(issues::listed(view));
                let tab = Update::IssueTab { key: tab.key, view };
                vec![tab, sizes, self.triage()]
            }
            None => vec![self.triage(), sizes],
        }
    }

    fn triage(&self) -> Update {
        Update::TriageQueue(Arc::new(triage::queue(self.now, &self.decisions)))
    }

    fn issue_preview(&self, id: &IssueId) -> Update {
        Update::IssuePreview {
            id: id.clone(),
            preview: issues::preview(self.now, id).map(Arc::new),
        }
    }

    /// The issue view's issue, with the Triage tab's queue: the view's
    /// triage keys act on an issue that the queue lists.
    fn issue_page(&self, target: &IssueTarget) -> Answer {
        let id = match target {
            IssueTarget::Id(id) => Some(id.clone()),
            IssueTarget::Ref {
                full_name, number, ..
            } => issues::id(full_name, *number),
        };
        let page = id.and_then(|id| issues::page(self.now, &id));
        let held = page.is_some();
        Answer {
            updates: vec![
                Update::IssuePage {
                    target: target.clone(),
                    page: page.map(Arc::new),
                },
                self.triage(),
                Update::IssueRead {
                    target: target.clone(),
                    reading: false,
                    failed: (!held).then(|| NOT_HELD.to_owned()),
                },
            ],
            held,
        }
    }

    /// Answer one request at `now_ms`. A sync key reads the world again
    /// as it is then; every other answer keeps the world's time, so two
    /// answers never disagree about when something happened.
    pub fn answer(&mut self, command: Command, now_ms: i64) -> Answer {
        let now = match &command {
            Command::Refresh
            | Command::SyncSections
            | Command::SyncBoard
            | Command::SyncEvents
            | Command::Resync(_)
            | Command::Next { sync: true }
            | Command::Shipped { sync: true, .. }
            | Command::IssueTab { sync: true, .. }
            | Command::OpenIssue { refresh: true, .. }
            | Command::Xray { refresh: true, .. } => {
                self.now = self.now.at(second(now_ms));
                self.now
            }
            _ => self.now,
        };
        match &command {
            Command::Open(_) => self.open = Some(command.clone()),
            Command::Close => self.open = None,
            Command::Preview(_) | Command::PreviewNumber(_) | Command::PreviewCommit { .. } => {
                self.preview = Some(command.clone());
            }
            Command::LandingRuns { .. } => self.runs = Some(command.clone()),
            Command::Xray { id, .. } => {
                self.xray = Some(Command::Xray {
                    id: id.clone(),
                    refresh: false,
                });
            }
            Command::XrayLeft(_) => self.xray = None,
            Command::IssueTab { tab, .. } => self.issue_tab = Some(*tab),
            Command::IssuePreview(id) => self.issue_preview = Some(id.clone()),
            Command::IssuesLeft => (self.issue_tab, self.issue_preview) = (None, None),
            Command::OpenIssue { target, .. } => self.issue = Some(target.clone()),
            Command::IssueLeft { target } if self.issue.as_ref() == Some(target) => {
                self.issue = None;
            }
            Command::LeftPr { .. } | Command::LeftIssue { .. } => self.left += 1,
            Command::Next { .. } => self.next = true,
            Command::CiBoard | Command::SyncBoard => self.board = true,
            _ => {}
        }
        let not_held = || NOT_HELD.to_owned();
        match command {
            Command::Refresh | Command::SyncSections => {
                let mut updates = vec![Update::Syncing(false)];
                updates.extend(self.section());
                Answer::of(updates)
            }
            Command::Show(index) => {
                if index < sections().len() {
                    self.shown = index;
                }
                Answer::of(self.section())
            }
            Command::SyncBoard | Command::CiBoard => {
                Answer::one(Update::CiBoard(Arc::new(world::board(now, &self.scope))))
            }
            // An open feed reads again.
            Command::SyncEvents | Command::Resync(_) => Answer::one(Update::EventsChanged),
            // The demo's world has no other repo.
            Command::ReadRepo(_) => Answer::one(Update::EventsChanged),
            Command::Open(id) => match world::holds_id(&id) {
                true => Answer::of(vec![
                    Update::Pr(Box::new(world::pr_view(now, id.number))),
                    Update::PrFixes {
                        issues: Arc::new(issues::closed_by(now, id.number)),
                        id,
                    },
                ]),
                false => Answer::not_held(Update::PrMissing(id)),
            },
            Command::Preview(id) => {
                let pr =
                    world::holds_id(&id).then(|| Box::new(world::pr_view(now, id.number).into()));
                Answer::one(Update::Preview { id, pr })
            }
            Command::PreviewNumber(pr) => {
                let view = world::holds(&pr.repo, pr.number)
                    .then(|| Box::new(world::pr_view(now, pr.number).into()));
                Answer::one(Update::PreviewNumber { pr, view })
            }
            Command::FetchPreview(pr) => match world::holds(&pr.repo, pr.number) {
                true => Answer::one(Update::PreviewNumber {
                    view: Some(Box::new(world::pr_view(now, pr.number).into())),
                    pr,
                }),
                false => Answer::not_held(Update::PreviewNumberFailed {
                    pr,
                    message: not_held(),
                    from_host: true,
                }),
            },
            Command::Find(target) => {
                let number = match &target {
                    PrTarget::Ref {
                        full_name, number, ..
                    } => world::holds(full_name, *number).then_some(*number),
                    PrTarget::Id(id) => world::holds_id(id).then_some(id.number),
                };
                match number {
                    Some(number) => Answer::one(Update::Found {
                        pr: Box::new(world::pr(now, number)),
                        target,
                    }),
                    None => Answer::not_held(Update::FindFailed {
                        target,
                        code: crate::ErrorCode::NotFound.as_str(),
                        message: not_held(),
                    }),
                }
            }
            // With the census of each window: the Shipped tab counts its
            // rows from the first frame, as the other tabs do. The tab
            // takes the one of its own window.
            Command::Next { .. } => {
                let mut updates = vec![self.next()];
                updates.extend(crate::shipped::SINCE_DAYS.map(|days| self.shipped(days)));
                Answer::of(updates)
            }
            Command::Shipped { days, .. } => Answer::one(self.shipped(days)),
            // Kept for this run only: the queue shows it, no file does.
            Command::Snooze { id, fingerprint } => {
                match fingerprint {
                    Some(_) => self.snoozed.insert(id.number),
                    None => self.snoozed.remove(&id.number),
                };
                Answer::one(self.next())
            }
            Command::SnoozeIssue { id, fingerprint } => {
                match fingerprint {
                    Some(at) => self.snoozed_issues.insert(id.to_string(), at),
                    None => self.snoozed_issues.remove(&id.to_string()),
                };
                Answer::one(self.next())
            }
            // Kept for this run only: Following shows it, no file does.
            Command::Follow { key } => {
                // The real rule: mine is the world's user's.
                let mine = match &key {
                    crate::follows::Key::Pr(id) => world::is_mine(id),
                    crate::follows::Key::Issue(_) => false,
                };
                let name = key.to_string();
                let now = self.follows.get(&name).map(|c| c.how);
                let how = crate::follows::after_toggle(mine, now);
                match how {
                    Some(how) => self
                        .follows
                        .insert(name, crate::follows::Choice { how, at_ms: now_ms }),
                    None => self.follows.remove(&name),
                };
                let mut updates = vec![Update::FollowChanged { key, how, mine }, self.followed()];
                // A change off track is a row of the queue on screen.
                updates.extend(self.next.then(|| self.next()));
                Answer::of(updates)
            }
            Command::Activity { filter, .. } => match world::activity(now, &self.scope, &filter) {
                Some(feed) => Answer::one(Update::Activity(Box::new(feed))),
                None => Answer::not_held(Update::ActivityFailed {
                    filter,
                    message: not_held(),
                }),
            },
            Command::Landed { filter, .. } => match world::landed(now, &self.scope, &filter) {
                Some(feed) => Answer::one(Update::Landed(Box::new(feed))),
                None => Answer::not_held(Update::LandedFailed {
                    filter,
                    message: not_held(),
                }),
            },
            Command::LandingRuns { repo, oid } | Command::PreviewCommit { repo, oid } => {
                match world::runs(now, &repo, &oid) {
                    Some(runs) => Answer::one(Update::LandingRuns(Arc::new(runs))),
                    None => Answer::not_held(Update::LandingRunsFailed {
                        repo,
                        oid,
                        message: not_held(),
                    }),
                }
            }
            Command::RunJobs {
                repo,
                run_id,
                attempt,
                ..
            } => match world::jobs(now, run_id) {
                // The world's runs ended: their job lists are final.
                Some(jobs) => Answer::one(Update::RunJobs {
                    repo,
                    run_id,
                    attempt,
                    jobs: Arc::new(jobs),
                    list: crate::rerun::JobList::Final,
                }),
                None => Answer::not_held(Update::RunJobsFailed {
                    repo,
                    run_id,
                    attempt,
                    message: not_held(),
                }),
            },
            Command::JobLog { job_id, .. } => match world::log(now, job_id) {
                Some(log) => Answer::one(Update::JobLog {
                    job_id,
                    log: Arc::new(LogRows::new(&log)),
                }),
                None => Answer::not_held(Update::JobLogFailed {
                    job_id,
                    not_ready: false,
                    message: not_held(),
                }),
            },
            Command::Search { seq, query } => match query.trim().eq_ignore_ascii_case(QUERY) {
                true => Answer::one(Update::Searched {
                    seq,
                    found: Arc::new(world::found(now, &self.scope)),
                }),
                false => Answer::not_held(Update::SearchFailed {
                    seq,
                    code: crate::ErrorCode::NotFound.as_str(),
                    message: format!("{NOT_HELD}; try `{QUERY}`"),
                }),
            },
            Command::OpenDiff(id) => match changed(&id).and_then(|n| changes::diff(now, n)) {
                Some(diff) => Answer::of(vec![
                    Update::Diff {
                        id: id.clone(),
                        diff: Arc::new(DiffRows::ordered(diff, self.order)),
                        current: true,
                    },
                    Update::Viewed {
                        viewed: Arc::new(changes::viewed(now, id.number)),
                        id,
                    },
                ]),
                None => Answer::not_held(Update::DiffFailed {
                    id,
                    message: not_held(),
                }),
            },
            // Kept for this run only, as the session keeps it in a file.
            Command::DiffOrder { id, order } => {
                self.order = order;
                match changed(&id).and_then(|n| changes::diff(now, n)) {
                    Some(diff) => Answer::one(Update::Diff {
                        id,
                        diff: Arc::new(DiffRows::ordered(diff, order)),
                        current: true,
                    }),
                    None => Answer::not_held(Update::DiffFailed {
                        id,
                        message: not_held(),
                    }),
                }
            }
            Command::Colour { id, paths, .. } => match changed(&id) {
                Some(n) => Answer::one(Update::Colours {
                    id,
                    head_oid: world::head(n),
                    files: changes::colours(n, &paths),
                }),
                None => Answer::not_held(Update::ColoursFailed {
                    id,
                    message: not_held(),
                }),
            },
            Command::Xray { id, .. } => match changed(&id).and_then(|n| changes::xray(now, n)) {
                // With the PR, as the session opens it: its threads are
                // the PR's (`T` on a row of the queue opens no PR view).
                Some(stored) => Answer::of(vec![
                    Update::Xray {
                        id: id.clone(),
                        stored: Arc::new(stored),
                        reading: false,
                        files_of: None,
                    },
                    Update::Pr(Box::new(world::pr_view(now, id.number))),
                ]),
                None => Answer::not_held(Update::XrayFailed {
                    id,
                    oid: None,
                    message: not_held(),
                }),
            },
            Command::CommitFiles { id, oid } => {
                let stored = (changed(&id).and_then(|n| changes::xray(now, n)))
                    .filter(|s| s.files.contains_key(&oid));
                match stored {
                    Some(stored) => Answer::one(Update::Xray {
                        id,
                        stored: Arc::new(stored),
                        reading: false,
                        files_of: Some(oid),
                    }),
                    None => Answer::not_held(Update::XrayFailed {
                        id,
                        oid: Some(oid),
                        message: not_held(),
                    }),
                }
            }
            // The search itself is the real one: it reads the rows on
            // screen only.
            Command::DiffSearch {
                seq,
                rows,
                threads,
                query,
            } => Answer::one(Update::DiffSearched {
                seq,
                found: Ok(Arc::new(crate::diff::find::search(&rows, &threads, &query))),
            }),
            // The dialog of a write is the real one, so it can be learnt
            // here; what GitHub refuses is refused before it asks. Its
            // `y` sends nothing: the front-end stops there, and so does
            // `Write` below.
            Command::Prepare { target, kind } if world::holds_id(&target.pr) => {
                let context = world::context(now, target.pr.number);
                match crate::review::refusal(kind, &context) {
                    None => Answer::one(Update::Prepared {
                        target,
                        kind,
                        context: Box::new(context),
                    }),
                    Some(message) => Answer::one(Update::WriteFailed {
                        target,
                        kind,
                        message,
                        unknown: false,
                        refresh_failed: None,
                    }),
                }
            }

            // ---- issues ----
            Command::IssueTab { tab, .. } => {
                // The session has no other tab, and says nothing of one.
                match tab <= Tab::defaults().len() {
                    true => Answer::of(self.issue_tab(tab)),
                    false => Answer::none(),
                }
            }
            Command::IssuePreview(id) => match self.issue_preview(&id) {
                missing @ Update::IssuePreview { preview: None, .. } => Answer::not_held(missing),
                preview => Answer::one(preview),
            },
            Command::OpenIssue { target, .. } => {
                let mut answer = self.issue_page(&target);
                // The demo keeps no visit: nothing is new since one.
                answer.updates.push(Update::IssueOpened {
                    target,
                    opened: None,
                    left: self.left,
                });
                answer
            }
            // Decisions are staged for this run only, as in the session;
            // `w` then says that nothing is sent.
            Command::TriageStage { items } => {
                let staged = self.decisions.stage(items, now_ms);
                Answer::of(vec![Update::TriageStaged(staged), self.triage()])
            }
            Command::TriageUnstage { items } => {
                self.decisions.unstage(items);
                Answer::one(self.triage())
            }
            Command::TriageSnooze { items } => {
                self.decisions.snooze(items);
                Answer::one(self.triage())
            }
            Command::TriageReplies => Answer::one(Update::TriageReplies {
                replies: Arc::new(crate::triage::replies(&Default::default(), &[])),
                error: None,
            }),

            // ---- what the demo never sends ----
            Command::Prepare { target, kind } => Answer::not_held(Update::WriteFailed {
                target,
                kind,
                message: NO_WRITE.into(),
                unknown: false,
                refresh_failed: None,
            }),
            Command::Write(write) => Answer::not_held(Update::WriteFailed {
                target: write.target,
                kind: write.kind,
                message: NO_WRITE.into(),
                unknown: false,
                refresh_failed: None,
            }),
            Command::PrepareViewed(plan) | Command::SendViewed(plan) => {
                Answer::not_held(Update::ViewedRefused {
                    pr: plan.pr,
                    message: NO_WRITE.into(),
                })
            }
            Command::PrepareRerun { pr, .. } => Answer::not_held(Update::RerunRefused {
                pr,
                message: NO_WRITE.into(),
            }),
            Command::Rerun(plan) => Answer::not_held(Update::RerunRefused {
                pr: plan.pr,
                message: NO_WRITE.into(),
            }),
            Command::TriagePrepare { .. } | Command::TriageSend { .. } => {
                Answer::not_held(Update::TriageRefused(NO_WRITE.into()))
            }
            // No browser starts, and nothing goes to the clipboard: the
            // world's pages do not exist.
            Command::Browse(_) => Answer::not_held(Update::BrowseFailed {
                message: not_held(),
            }),
            Command::Copy { .. } | Command::CopyText(_) => Answer::not_held(Update::CopyFailed {
                message: not_held(),
            }),
            Command::SaveTheme(_) => Answer::not_held(Update::ThemeNotSaved {
                message: NOT_SAVED.into(),
            }),

            // ---- what the world does not hold ----
            Command::Overlap(repo) => {
                // An explicit ask wins over the scope, as in the session.
                let map = match &repo {
                    None => Some(changes::overlap_map(now, None, &self.scope)),
                    Some(name) if world::holds_repo(name) => {
                        Some(changes::overlap_map(now, Some(name), &Active::Off))
                    }
                    Some(_) => None,
                };
                match map {
                    Some(map) => Answer::one(Update::Overlap(Arc::new(map))),
                    None => Answer::not_held(Update::OverlapFailed(not_held())),
                }
            }
            Command::XrayPath { ask, .. } => Answer::not_held(Update::XrayPathFailed {
                ask,
                message: not_held(),
            }),
            Command::Compare { id, a, b, .. } => {
                match changed(&id).and_then(|n| changes::compare(now, n, &a, &b)) {
                    Some(compare) => Answer::one(Update::Compare {
                        id,
                        a,
                        b,
                        compare: Some(Arc::new(compare)),
                        reading: false,
                        counting: false,
                        slow: Vec::new(),
                        budget_reached: false,
                    }),
                    None => Answer::not_held(Update::CompareFailed {
                        id,
                        a,
                        b,
                        message: not_held(),
                        counting: false,
                    }),
                }
            }
            // Whole at once: nothing is left to read.
            Command::CompareDiff {
                id, a, b, paths, ..
            } => match changed(&id).and_then(|n| changes::compare_diff(now, n, &a, &b, &paths)) {
                Some((whole, colours)) => {
                    let mut updates = vec![Update::CompareDiff {
                        id: id.clone(),
                        a: a.clone(),
                        b: b.clone(),
                        whole: Arc::new(whole),
                    }];
                    updates.extend(colours.into_iter().map(|colours| Update::CompareColours {
                        id: id.clone(),
                        a: a.clone(),
                        b: b.clone(),
                        colours: Arc::new(colours),
                    }));
                    Answer::of(updates)
                }
                None => Answer::not_held(Update::CompareDiffFailed {
                    id,
                    a,
                    b,
                    message: not_held(),
                }),
            },
            Command::CommitDiff { id, oid } => {
                let of = changed(&id)
                    .and_then(|n| changes::commit_diff(now, n, oid.as_deref(), self.order));
                match of {
                    Some(d) => Answer::one(Update::CommitDiff {
                        id,
                        steps: Arc::new(d.steps),
                        at: d.at,
                        total: d.total,
                        diff: Arc::new(d.rows),
                    }),
                    None => Answer::not_held(Update::CommitDiffFailed {
                        id,
                        oid,
                        message: not_held(),
                    }),
                }
            }
            // The world holds no blame: each part of the card says so.
            Command::LineOrigin(ask) => {
                let mut origin = crate::xray::line::Origin::new(*ask);
                origin.base = Part::Failed(not_held());
                origin.blamed = Part::Failed(not_held());
                origin.prs = Part::Failed(not_held());
                origin.threads = Part::Failed(not_held());
                Answer::not_held(Update::LineOrigin(Arc::new(origin)))
            }
            // No read runs to stop.
            Command::LineLeft(_) => Answer::none(),
            Command::SinceDiff { id, from, to } => {
                let since =
                    changed(&id).and_then(|n| changes::since_diff(now, n, &from, &to, self.order));
                match since {
                    Some(since) => Answer::one(Update::SinceDiff {
                        id,
                        from,
                        to,
                        since: Arc::new(since),
                    }),
                    None => Answer::not_held(Update::SinceDiffFailed {
                        id,
                        from,
                        to,
                        message: not_held(),
                    }),
                }
            }
            Command::Context { id, path, .. } => Answer::not_held(Update::ContextFailed {
                id,
                path,
                message: not_held(),
            }),
            Command::Doctor(_) => Answer::not_held(Update::DoctorFailed(not_held())),

            // What the user did or saw, which the real session keeps
            // for later: the demo says nothing. It keeps the scope for this
            // run: each view asks again under it.
            Command::Scope(saved) => {
                self.scope = Active::of(saved.as_ref(), &[]);
                Answer::none()
            }
            Command::Prefetch(_)
            | Command::FeedOnScreen(_)
            | Command::Close
            | Command::Focus(_)
            | Command::Active
            | Command::Remember(_)
            | Command::HideDrafts(_)
            | Command::DiffWrap(_)
            | Command::LargeHeader(_)
            | Command::StartLine { .. }
            | Command::HidePreview(_)
            | Command::HideDiffFiles(_)
            | Command::DiffHideSpace(_)
            | Command::Sort { .. }
            | Command::Looked { .. }
            | Command::LandedLooked { .. }
            | Command::SeenHunks { .. }
            | Command::LeftPr { .. }
            | Command::DiffLeft(_)
            | Command::XrayLeft(_)
            | Command::CompareLeft(_)
            | Command::CompareDiffAt { .. }
            | Command::IssuesLeft
            | Command::LeftIssue { .. }
            | Command::IssueLeft { .. }
            | Command::TriageAsked(_)
            | Command::RepoPaths { .. } => Answer::none(),
        }
    }
}

/// Whole seconds, as a host's times are.
fn second(ms: i64) -> i64 {
    ms.div_euclid(1_000) * 1_000
}

/// The number of a PR of the world: what `changes` is asked by.
fn changed(id: &PrId) -> Option<u64> {
    world::holds_id(id).then_some(id.number)
}

/// How many rows each author has in each repo with the same labels, as the
/// cache counts a list for its tab: a scope counts from them.
fn rows_of<'a>(
    rows: impl Iterator<
        Item = (
            &'a String,
            &'a Option<String>,
            gic_proto::AuthorKind,
            &'a Vec<crate::cache::Label>,
        ),
    >,
) -> Vec<RowsOf> {
    let mut out: Vec<RowsOf> = Vec::new();
    for (repo, author, kind, labels) in rows {
        let row = RowsOf {
            repo: repo.clone(),
            author: author.clone(),
            kind,
            labels: labels.iter().map(|l| l.name.clone()).collect(),
            n: 0,
        };
        let at = (out.iter())
            .position(|r| RowsOf { n: 0, ..r.clone() } == row)
            .unwrap_or_else(|| {
                out.push(row);
                out.len() - 1
            });
        out[at].n += 1;
    }
    out
}

/// The demo's session, in place of `session::run`: it answers each
/// command until the front-end closes the channel, and reads its world
/// again every [`POLL`]. Answers are built
/// on the blocking pool: syntax colour and markdown take milliseconds,
/// and a busy async worker delays the UI's timers.
pub async fn run(
    mut commands: mpsc::Receiver<Command>,
    updates: mpsc::Sender<Update>,
    clock: fn() -> i64,
) {
    let mut demo = Demo::live(clock());
    let mut next = demo.start();
    let mut poll = tokio::time::interval_at(tokio::time::Instant::now() + POLL, POLL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        for update in next {
            if updates.send(update).await.is_err() {
                return;
            }
        }
        let command = tokio::select! {
            command = commands.recv() => match command {
                Some(command) => Some(command),
                None => return,
            },
            _ = poll.tick() => None,
        };
        let answered = tokio::task::spawn_blocking(move || {
            let updates = match command {
                Some(command) => demo.answer(command, clock()).updates,
                None => demo.poll(clock()),
            };
            (demo, updates)
        })
        .await;
        let Ok((state, answered)) = answered else {
            return;
        };
        (demo, next) = (state, answered);
    }
}

#[cfg(test)]
mod tests;
