//! `ngt demo` (ADR 0038): the app on demo data, with no token.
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

pub mod world;

use std::collections::BTreeSet;
use std::sync::Arc;

use tokio::sync::mpsc;

use crate::ci_log::LogRows;
use crate::diff::rows::DiffRows;
use crate::grammar::PrTarget;
use crate::session::{Command, Section, Update};
use crate::xray::line::Part;
use world::Time;

/// On every screen of the demo, in the header.
pub const MARK: &str = "demo data";
/// What a write key says in the demo.
pub const NO_WRITE: &str = "demo data: nothing is sent";
/// What a request says that the demo's world does not hold.
pub const NOT_HELD: &str = "demo data: the demo does not hold this";
/// What a setting says that the demo does not keep.
pub const NOT_SAVED: &str = "demo data: nothing is saved";

/// Text the demo must never show, in lower case: the founder's login,
/// and a link to GitHub. The account's label (`<viewer>@github.com`)
/// has no slash. The takes check each frame against it, and the tests
/// each answer of the world.
pub const DENIED: [&str; 2] = ["torben", "github.com/"];

/// The PR whose diff, history and write context the world holds.
const DETAILED: u64 = 4812;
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
    /// The section on screen.
    shown: usize,
    /// What the views on screen read last, each read again by `poll`:
    /// the open PR, the preview, a landing's runs, a PR's history, and
    /// whether the queue and the board were asked for.
    open: Option<Command>,
    preview: Option<Command>,
    runs: Option<Command>,
    xray: Option<Command>,
    next: bool,
    board: bool,
}

impl Demo {
    /// For the films: the world at a fixed moment.
    pub fn film(now_ms: i64) -> Self {
        Self::new(Time::film(second(now_ms)))
    }

    /// For `ngt demo`: the world as read at `now_ms`.
    pub fn live(now_ms: i64) -> Self {
        Self::new(Time::live(second(now_ms)))
    }

    fn new(now: Time) -> Self {
        Self {
            now,
            snoozed: world::SNOOZED.into_iter().collect(),
            follows: world::follows(),
            shown: 0,
            open: None,
            preview: None,
            runs: None,
            xray: None,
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
            .map(|v| {
                // Per repo, author and labels, as the cache counts them.
                let mut rows_of: Vec<crate::scope::RowsOf> = Vec::new();
                for pr in &v.prs {
                    let labels: Vec<String> = pr.labels.iter().map(|l| l.name.clone()).collect();
                    let same = |r: &&mut crate::scope::RowsOf| {
                        r.repo == pr.pr_ref.full_name
                            && r.author == pr.author_login
                            && r.kind == pr.author_kind
                            && r.labels == labels
                    };
                    match rows_of.iter_mut().find(same) {
                        Some(r) => r.n += 1,
                        None => rows_of.push(crate::scope::RowsOf {
                            repo: pr.pr_ref.full_name.clone(),
                            author: pr.author_login.clone(),
                            kind: pr.author_kind,
                            labels,
                            n: 1,
                        }),
                    }
                }
                crate::cache::SectionSize {
                    key: v.key.clone(),
                    sync: v.sync.clone(),
                    rows_of,
                }
            })
            .collect();
        let mut updates = Vec::new();
        updates.extend(views.into_iter().nth(self.shown).map(Update::Section));
        updates.push(Update::SectionSizes(sizes));
        updates
    }

    fn next(&self) -> Update {
        Update::Next {
            shown: Arc::new(world::next(self.now, &self.snoozed, &self.follows)),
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
                Answer::one(Update::CiBoard(Arc::new(world::board(now))))
            }
            // An open feed reads again.
            Command::SyncEvents | Command::Resync(_) => Answer::one(Update::EventsChanged),
            Command::Open(id) => match world::holds_id(&id) {
                true => Answer::one(Update::Pr(Box::new(world::pr_view(now, id.number)))),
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
            Command::SnoozeIssue { .. } => Answer::one(self.next()),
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
            Command::Activity { filter, .. } => {
                let default = crate::events::Filter {
                    limit: filter.limit,
                    ..Default::default()
                };
                match filter == default {
                    true => Answer::one(Update::Activity(Box::new(crate::events::Feed {
                        filter,
                        ..world::activity(now)
                    }))),
                    false => Answer::not_held(Update::ActivityFailed {
                        filter,
                        message: not_held(),
                    }),
                }
            }
            Command::Landed { filter, .. } => {
                let default = crate::landed::Filter {
                    limit: filter.limit,
                    ..Default::default()
                };
                match filter == default {
                    true => Answer::one(Update::Landed(Box::new(crate::landed::Feed {
                        filter,
                        ..world::landed(now)
                    }))),
                    false => Answer::not_held(Update::LandedFailed {
                        filter,
                        message: not_held(),
                    }),
                }
            }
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
                    found: Arc::new(world::found(now)),
                }),
                false => Answer::not_held(Update::SearchFailed {
                    seq,
                    code: crate::ErrorCode::NotFound.as_str(),
                    message: format!("{NOT_HELD}; try `{QUERY}`"),
                }),
            },
            Command::OpenDiff(id) if detailed(&id) => Answer::of(vec![
                Update::Diff {
                    id: id.clone(),
                    diff: Arc::new(DiffRows::ordered(world::diff(now), world::ORDER)),
                    current: true,
                },
                Update::Viewed {
                    id,
                    viewed: Arc::new(world::viewed(now)),
                },
            ]),
            Command::DiffOrder { id, order } if detailed(&id) => Answer::one(Update::Diff {
                id,
                diff: Arc::new(DiffRows::ordered(world::diff(now), order)),
                current: true,
            }),
            Command::OpenDiff(id) | Command::DiffOrder { id, .. } => {
                Answer::not_held(Update::DiffFailed {
                    id,
                    message: not_held(),
                })
            }
            Command::Colour { id, paths, .. } if detailed(&id) => Answer::one(Update::Colours {
                id,
                head_oid: world::head(DETAILED),
                files: world::colours(now, &paths),
            }),
            Command::Colour { id, .. } => Answer::not_held(Update::ColoursFailed {
                id,
                message: not_held(),
            }),
            Command::Xray { id, .. } if detailed(&id) => Answer::one(Update::Xray {
                id,
                stored: Arc::new(world::xray(now)),
                reading: false,
                files_of: None,
            }),
            Command::Xray { id, .. } => Answer::not_held(Update::XrayFailed {
                id,
                oid: None,
                message: not_held(),
            }),
            Command::CommitFiles { id, oid } => Answer::not_held(Update::XrayFailed {
                id,
                oid: Some(oid),
                message: not_held(),
            }),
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
            Command::Prepare { target, kind } if detailed(&target.pr) => {
                Answer::one(Update::Prepared {
                    target,
                    kind,
                    context: world::context(),
                })
            }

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
            Command::Overlap(_) => Answer::not_held(Update::OverlapFailed(not_held())),
            Command::XrayPath { ask, .. } => Answer::not_held(Update::XrayPathFailed {
                ask,
                message: not_held(),
            }),
            Command::Compare { id, a, b, .. } => Answer::not_held(Update::CompareFailed {
                id,
                a,
                b,
                message: not_held(),
                counting: false,
            }),
            Command::CompareDiff { id, a, b, .. } => Answer::not_held(Update::CompareDiffFailed {
                id,
                a,
                b,
                message: not_held(),
            }),
            Command::CommitDiff { id, oid } => Answer::not_held(Update::CommitDiffFailed {
                id,
                oid,
                message: not_held(),
            }),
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
            Command::SinceDiff { id, from, to } => Answer::not_held(Update::SinceDiffFailed {
                id,
                from,
                to,
                message: not_held(),
            }),
            Command::Context { id, path, .. } => Answer::not_held(Update::ContextFailed {
                id,
                path,
                message: not_held(),
            }),
            Command::IssueTab { tab, .. } => match crate::issues::Tab::defaults().get(tab) {
                Some(tab) => Answer::not_held(Update::IssueTabFailed {
                    key: tab.key.clone(),
                    message: not_held(),
                }),
                // The Triage tab.
                None => Answer::not_held(Update::TriageFailed(not_held())),
            },
            Command::IssuePreview(id) => {
                Answer::not_held(Update::IssuePreview { id, preview: None })
            }
            Command::OpenIssue { target, .. } => Answer {
                updates: vec![
                    Update::IssuePage {
                        target: target.clone(),
                        page: None,
                    },
                    Update::IssueRead {
                        target,
                        reading: false,
                        failed: Some(not_held()),
                    },
                ],
                held: false,
            },
            Command::TriageStage { .. }
            | Command::TriageUnstage { .. }
            | Command::TriageSnooze { .. }
            | Command::TriageReplies => Answer::not_held(Update::TriageFailed(not_held())),
            Command::Doctor(_) => Answer::not_held(Update::DoctorFailed(not_held())),

            // What the user did or saw, which the real session keeps
            // for later: the demo keeps nothing, and says nothing.
            Command::Prefetch(_)
            | Command::FeedOnScreen(_)
            | Command::Close
            | Command::Focus(_)
            | Command::Active
            | Command::Remember(_)
            | Command::HideDrafts(_)
            | Command::Scope(_)
            | Command::DiffWrap(_)
            | Command::SmallHeader(_)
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

fn detailed(id: &ngt_proto::PrId) -> bool {
    id.number == DETAILED && world::holds_id(id)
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
