//! A landing's workflow runs (NEX-290): Enter or `C` on a landed commit
//! with no PR, or `C` on a red one. The newest run of each workflow, from the cache, worst
//! first. Enter on a run that did not pass opens its first failing job's
//! log, so a red direct push ends in ngt, not in the browser. Under a
//! failing run are its failing jobs (NEX-304), as the cache holds them;
//! Enter on one opens its log. The jobs of a run are read once for each
//! attempt and stored; until then its row says they are not known. A PR's
//! checks have their own view (`ci.rs`): they are job rows of a PR's
//! detail; these are run rows of a commit.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crossterm::event::KeyCode;
use jiff::tz::TimeZone;
use ngt_core::checks::Outcome;
use ngt_core::landed::{Ci, LandingRuns, RUNS_APPEAR_MS, RunJobs, WorkflowRun};
use ngt_core::rerun::{JobInfo, JobList};
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::checks;
use super::landed::TITLE_MIN;
use super::rows::{Gone, Kind, Rows};
use super::status::{Fresh, Message, NOT_KNOWN, READ_FAILED, SYNC_FAILED, feeds_stale_after_ms};
use super::text::{cell, clean, right, width, wrap_indented};
use super::{Component, Ctx, Fact};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::duration;
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::theme::Theme;

pub const NAME: &str = "Runs";

const ENTRIES: [Entry; 7] = [
    Entry {
        keys: &[
            Key::char('j'),
            Key::plain(KeyCode::Down),
            Key::char('k'),
            Key::plain(KeyCode::Up),
        ],
        hint: "j/k",
        label: "move",
        priority: 1,
        group: Group::Navigate,
        short: "move",
    },
    Entry {
        keys: &[Key::plain(KeyCode::Enter), Key::char('l')],
        hint: "enter",
        label: "log",
        priority: 1,
        group: Group::Navigate,
        short: "log",
    },
    Entry {
        keys: &[
            Key::plain(KeyCode::PageDown),
            Key::char(' '),
            Key::plain(KeyCode::PageUp),
        ],
        hint: "pgdn/pgup",
        label: "page",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "page",
    },
    Entry {
        keys: &[
            Key::char('g'),
            Key::plain(KeyCode::Home),
            Key::char('G'),
            Key::plain(KeyCode::End),
        ],
        hint: "g/G",
        label: "first/last",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "ends",
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 2,
        group: Group::View,
        short: "sync",
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open run",
        priority: 1,
        group: Group::Act,
        short: "open run",
    },
    crate::keys::COPY,
];

const KEYS: &[Entry] = &ENTRIES;

/// The keys when the runs list does not reach the commit: no run to
/// open, so `o` opens the commit.
const BEYOND_KEYS: &[Entry] = &{
    let mut keys = ENTRIES;
    keys[BROWSE] = Entry {
        label: "open commit",
        short: "open commit",
        ..ENTRIES[BROWSE]
    };
    keys
};

/// The keys on a job's row: `o` opens the job.
const JOB_KEYS: &[Entry] = &{
    let mut keys = ENTRIES;
    keys[BROWSE] = Entry {
        label: "open job",
        short: "open job",
        ..ENTRIES[BROWSE]
    };
    keys
};

const MOVE: usize = 0;
const LOG: usize = 1;
const PAGE: usize = 2;
const ENDS: usize = 3;
const SYNC: usize = 4;
const BROWSE: usize = 5;

/// The cursor, a space, the run's mark and a space.
const LEAD: usize = 4;
/// A job's row is this much further right than its run's.
const INDENT: usize = 3;
/// Cells of the time: `23h 59m`.
const TIME_W: usize = 7;
/// Cells of the event: `merge_group`, the longest stored, and a space.
const EVENT_W: usize = 12;
/// A run's name takes at most this many cells.
const NAME_MAX: usize = 60;

/// Cells of each column at one width; 0: not shown.
#[derive(Debug, Clone, Copy)]
struct Columns {
    name: usize,
    state: usize,
    time: usize,
    event: usize,
}

impl Columns {
    /// `names` and `words`: the widest name and state, measured when the
    /// rows change. The event goes first, then the time: the run and its
    /// state stay.
    fn at(cols: usize, names: usize, words: usize) -> Self {
        let state = words + 1;
        let room = |taken: usize| cols.saturating_sub(LEAD + state + taken);
        let time = if room(TIME_W) >= TITLE_MIN { TIME_W } else { 0 };
        let event = if room(time + 2 + EVENT_W) >= TITLE_MIN {
            EVENT_W
        } else {
            0
        };
        let taken = time + if event > 0 { 2 + event } else { 0 };
        Self {
            name: (names + 1)
                .clamp(TITLE_MIN, NAME_MAX)
                .min(room(taken).max(8)),
            state,
            time,
            event,
        }
    }
}

/// The failing runs whose jobs one visit reads by itself, worst first. The
/// jobs of the others are read on Enter.
const JOBS_PER_VISIT: usize = 10;

/// What the rows are named by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Id {
    Run(u64),
    Job(u64),
}

/// One row: a run, a failing job of a run, or why a failing run shows no
/// job. Indexes into the data.
#[derive(Debug, Clone, Copy)]
enum Row {
    Run(usize),
    /// The run, its place in `jobs`, the job.
    Job(usize, usize, usize),
    /// The run, and its place in `jobs` when they are read.
    NoJobs(usize, Option<usize>),
}

impl Row {
    fn kind(self) -> Kind {
        match self {
            Self::Run(_) | Self::Job(..) => Kind::Item,
            Self::NoJobs(..) => Kind::Text,
        }
    }

    fn run(self) -> usize {
        match self {
            Self::Run(r) | Self::Job(r, ..) | Self::NoJobs(r, _) => r,
        }
    }
}

/// A read of a run's jobs on its way.
#[derive(Debug, Clone, Copy)]
struct Asked {
    run_id: u64,
    attempt: u32,
    /// Enter asked: the answer opens the first failing job's log.
    open: bool,
}

/// A run that did not pass may have a failing job to read.
fn may_have_failed(r: &WorkflowRun) -> bool {
    !matches!(r.outcome(), Outcome::Passed | Outcome::Skipped)
}

/// A run's state in words; an unknown one says what the host sent.
pub(super) fn word(r: &WorkflowRun) -> String {
    match r.outcome() {
        Outcome::Unknown => {
            let raw = r.conclusion.as_deref().unwrap_or(r.status.as_str());
            format!("{NOT_KNOWN} ({})", clean(raw))
        }
        o => o.word().to_owned(),
    }
}

/// A failed job's state; `timed_out` and the like as the host says it.
fn job_word(j: &JobInfo) -> String {
    match j.conclusion.as_deref() {
        Some("failure") | None => Outcome::Failed.word().to_owned(),
        Some(c) => clean(c).replace('_', " "),
    }
}

pub struct RunsView {
    repo: String,
    oid: String,
    /// The commit's first line: host text.
    title: String,
    data: Option<Arc<LandingRuns>>,
    /// The rows shown: the runs, with the failing jobs under theirs.
    rows: Vec<Row>,
    /// The widest name and state of the rows, in cells.
    names: usize,
    words: usize,
    /// The chosen run or job and the scroll (NEX-441).
    list: Rows<Id>,
    /// The last read of the cache failed: why. Rows read before stay.
    error: Option<String>,
    /// The first read on its way.
    wait: super::status::Wait,
    /// My world's sync runs now.
    reading: bool,
    note: Option<Message>,
    /// The run whose jobs were asked for, until they come.
    asked: Option<Asked>,
    /// The runs and attempts whose jobs this visit asked for by itself.
    read: HashSet<(u64, u32)>,
    /// Those whose last read failed.
    failed: HashSet<(u64, u32)>,
    /// Those whose last read gave a list that is not final.
    not_final: HashSet<(u64, u32)>,
    /// The cache holds a newer attempt of a run than the rows: read them
    /// again after the frame.
    reread: bool,
    /// The last read of a run's jobs failed: why.
    jobs_error: Option<String>,
    /// The log to open: the app takes it (`Component::take_action`).
    opens: Option<Action>,
    tz: TimeZone,
}

impl RunsView {
    pub fn new(repo: String, oid: String, title: String, tz: TimeZone) -> Self {
        Self {
            repo,
            oid,
            title,
            data: None,
            rows: Vec::new(),
            names: 0,
            words: "STATE".len(),
            list: Rows::default(),
            error: None,
            wait: super::status::Wait::default(),
            reading: false,
            note: None,
            asked: None,
            read: HashSet::new(),
            failed: HashSet::new(),
            not_final: HashSet::new(),
            reread: false,
            jobs_error: None,
            opens: None,
            tz,
        }
    }

    fn runs(&self) -> &[WorkflowRun] {
        self.data.as_ref().map_or(&[], |d| d.runs.as_slice())
    }

    /// The run under the cursor, or the run of the job there.
    fn chosen(&self) -> Option<&WorkflowRun> {
        let row = self.rows.get(self.list.at())?;
        self.runs().get(row.run())
    }

    /// The failing job under the cursor: its run's jobs, and its place.
    fn chosen_job(&self) -> Option<(&RunJobs, usize)> {
        match *self.rows.get(self.list.at())? {
            Row::Job(_, jobs, at) => Some((self.data.as_ref()?.jobs.get(jobs)?, at)),
            _ => None,
        }
    }

    /// Enter opens a log, or reads the jobs to open one.
    fn opens_a_log(&self) -> bool {
        self.chosen_job().is_some() || self.chosen().is_some_and(may_have_failed)
    }

    fn id(&self, row: Row) -> Option<Id> {
        let d = self.data.as_ref()?;
        match row {
            Row::Run(r) => Some(Id::Run(d.runs.get(r)?.run_id)),
            Row::Job(_, jobs, at) => Some(Id::Job(d.jobs.get(jobs)?.failed.get(at)?.id)),
            Row::NoJobs(..) => None,
        }
    }

    fn kind(&self) -> impl Fn(usize) -> Kind + '_ {
        |i| self.rows.get(i).map_or(Kind::Text, |r| r.kind())
    }

    /// A sync came after the landing, and its list does not reach it.
    fn beyond_list(&self) -> bool {
        self.data.as_ref().is_some_and(|d| d.beyond_list())
    }

    fn short(&self) -> String {
        self.oid.chars().take(7).collect()
    }

    /// The cursor on row `at`.
    fn go(&mut self, at: Option<usize>) {
        let key = at.and_then(|i| self.rows.get(i)).and_then(|r| self.id(*r));
        self.list.put(at, key);
    }

    /// `data` with the jobs held of the same attempts: a cache read that
    /// started before they were stored lacks them, and they do not change.
    fn with_held_jobs(&self, data: &Arc<LandingRuns>) -> Arc<LandingRuns> {
        let Some(old) = self.data.as_ref().filter(|d| !d.jobs.is_empty()) else {
            return Arc::clone(data);
        };
        let attempt = |r: &WorkflowRun| (r.run_id, r.attempt);
        let before: HashMap<u64, u32> = old.runs.iter().map(attempt).collect();
        let now: HashMap<u64, u32> = data.runs.iter().map(attempt).collect();
        let come: HashSet<u64> = data.jobs.iter().map(|j| j.run_id).collect();
        let held: Vec<RunJobs> = old
            .jobs
            .iter()
            .filter(|j| !come.contains(&j.run_id))
            .filter(|j| {
                now.get(&j.run_id)
                    .is_some_and(|a| before.get(&j.run_id) == Some(a))
            })
            .cloned()
            .collect();
        if held.is_empty() {
            return Arc::clone(data);
        }
        let mut data = (**data).clone();
        data.jobs.extend(held);
        Arc::new(data)
    }

    /// New rows; the cursor stays on its run or job if it is still there.
    fn take(&mut self, data: &Arc<LandingRuns>) {
        let data = &self.with_held_jobs(data);
        let places: HashMap<u64, usize> = data
            .jobs
            .iter()
            .enumerate()
            .map(|(i, j)| (j.run_id, i))
            .collect();
        self.rows.clear();
        for (r, run) in data.runs.iter().enumerate() {
            self.rows.push(Row::Run(r));
            let place = places.get(&run.run_id).copied();
            let failed = place.map_or(0, |p| data.jobs[p].failed.len());
            if let Some(p) = place {
                self.rows.extend((0..failed).map(|j| Row::Job(r, p, j)));
            }
            if failed == 0 && run.outcome() == Outcome::Failed {
                self.rows.push(Row::NoJobs(r, place));
            }
        }
        let jobs = || data.jobs.iter().flat_map(|j| &j.failed);
        self.names = data
            .runs
            .iter()
            .map(|r| width(&clean(&r.name)))
            .chain(jobs().map(|j| INDENT + width(&clean(&j.name))))
            .max()
            .unwrap_or(0);
        self.words = data
            .runs
            .iter()
            .map(|r| width(&word(r)))
            .chain(jobs().map(|j| width(&job_word(j))))
            .chain(["STATE".len()])
            .max()
            .unwrap_or(0);
        self.data = Some(Arc::clone(data));
        self.error = None;
        self.wait.end();
        let at = self
            .list
            .placed(Gone::Place, self.rows.len(), self.kind(), |id| {
                self.rows.iter().position(|r| self.id(*r) == Some(*id))
            });
        self.go(at);
    }

    /// The jobs of a run came. They show under it when they are final;
    /// after Enter, the failing job's log opens. A sync can have brought
    /// another attempt meanwhile, to the rows or only to the cache: then
    /// they are not the jobs of the run shown.
    fn jobs_came(&mut self, asked: Asked, jobs: &[JobInfo], list: JobList) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(run) = data.runs.iter().find(|r| r.run_id == asked.run_id) else {
            if asked.open {
                let text = "a newer run replaced the one whose jobs you asked for";
                self.note = Some(Message::info(text));
            }
            return;
        };
        if run.attempt != asked.attempt {
            if asked.open {
                self.note = Some(Message::info(format!(
                    "{} ran again: attempt {} · enter reads its jobs",
                    clean(&run.name),
                    run.attempt
                )));
            }
            return;
        }
        if list == JobList::OtherAttempt {
            self.reread = true;
            // Nothing more of the old attempt.
            self.read.insert((asked.run_id, asked.attempt));
            if asked.open {
                self.note = Some(Message::info(format!(
                    "{} ran again: reading its newest attempt",
                    clean(&run.name)
                )));
            }
            return;
        }
        if list != JobList::Final {
            self.not_final.insert((run.run_id, run.attempt));
        }
        let jobs = RunJobs {
            run_id: run.run_id,
            total: jobs.len() as u64,
            failed: jobs.iter().filter(|j| j.failed()).cloned().collect(),
        };
        if list == JobList::Final {
            let mut data = (*data).clone();
            data.jobs.retain(|j| j.run_id != run.run_id);
            data.jobs.push(jobs.clone());
            self.take(&Arc::new(data));
        }
        if asked.open {
            self.opens = self.open_log(run, &jobs, list, 0);
        }
    }

    /// The log of the run's failing job `at`; with none, a message why.
    /// `list`: whether these are all its jobs.
    fn open_log(
        &mut self,
        run: &WorkflowRun,
        jobs: &RunJobs,
        list: JobList,
        at: usize,
    ) -> Option<Action> {
        let name = clean(&run.name);
        if jobs.failed.is_empty() {
            self.note = Some(Message::info(match list {
                JobList::Running => {
                    format!("no failing job of {name} yet: the run still runs · o opens the run")
                }
                // A run that fails before it starts has no job: a bad
                // workflow file, for example.
                JobList::Final if jobs.total == 0 => {
                    format!("no job ran in {name} · o opens the run")
                }
                JobList::Final => {
                    let attempt = run.attempt;
                    format!(
                        "no failing job in attempt {attempt} of {name} · r syncs · o opens the run"
                    )
                }
                _ => format!(
                    "no failing job of {name} read: the list is not final · o opens the run"
                ),
            }));
            return None;
        }
        let log = super::log::LogView::of_landing(
            self.repo.clone(),
            self.oid.clone(),
            run,
            (jobs.failed.clone(), list),
            at,
            self.tz.clone(),
        );
        Some(Action::Push(Box::new(log)))
    }

    /// Read the jobs of a run's attempt from the host.
    fn ask(&mut self, run_id: u64, attempt: u32, open: bool) -> Command {
        self.asked = Some(Asked {
            run_id,
            attempt,
            open,
        });
        self.jobs_error = None;
        Command::RunJobs {
            repo: self.repo.clone(),
            run_id,
            attempt,
            open,
        }
    }

    /// The commit, then what the runs say and what went wrong.
    fn header(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let mut out = vec![Line::from(vec![
            Span::styled(format!(" {} ", self.short()), t.body),
            Span::styled(clean(&self.title), t.title),
            Span::styled(format!(" · {}", clean(&self.repo)), t.muted),
        ])];
        // The header says it failed; here is why.
        if let Some(e) = &self.error {
            out.push(Line::styled(
                format!(" {} cannot read the runs: {}", t.icons.bad, clean(e)),
                t.alert,
            ));
        }
        if let Some(e) = &self.jobs_error {
            out.push(Line::styled(
                format!(" {} {}", t.icons.bad, clean(e)),
                t.alert,
            ));
        }
        if self.data.as_ref().is_some_and(|d| d.sync_failed) {
            out.push(Line::styled(
                format!(
                    " {} this repo failed to sync: the rows may be old",
                    t.icons.bad
                ),
                t.alert,
            ));
        }
        let Some(d) = &self.data else {
            if self.error.is_none() {
                out.push(Line::styled(
                    self.wait.label("the runs", t.icons.ellipsis, ctx.now_ms),
                    t.muted,
                ));
            }
            return out;
        };
        // NEX-333: what failed beyond these runs, as its row says.
        if let Some(words) = super::landed::checks_words(&d.failed_checks) {
            out.push(Line::from(vec![
                Span::styled(" OTHER CHECKS ", t.faint),
                Span::styled(format!("{} {words}", t.icons.bad), t.alert),
            ]));
        }
        if d.runs.is_empty() {
            return out;
        }
        let count = |o: Outcome| d.runs.iter().filter(|r| r.outcome() == o).count();
        let summary: Vec<String> = [
            Outcome::Failed,
            Outcome::Running,
            Outcome::Unknown,
            Outcome::Cancelled,
            Outcome::Passed,
            Outcome::Skipped,
        ]
        .into_iter()
        .filter(|o| count(*o) > 0)
        .map(|o| format!("{} {}", count(o), o.word()))
        .collect();
        let mut line = vec![
            // A section head in faint capitals (NEX-259).
            Span::styled(" RUNS ", t.faint),
            Span::raw(summary.join(", ")),
        ];
        if d.replaced > 0 {
            let runs = if d.replaced == 1 { "run" } else { "runs" };
            line.push(Span::styled(
                format!(" · {} older {runs} not counted", d.replaced),
                t.muted,
            ));
        }
        // A count of what was read, not of what ran.
        if !d.complete {
            line.push(Span::styled(" · runs list not whole", t.warn));
        }
        out.push(Line::from(line));
        out
    }

    /// Why no run shows: never "passing" for what is not known.
    pub(super) fn empty(d: &LandingRuns, now_ms: i64) -> &'static str {
        match (d.ci_at(now_ms), d.ci) {
            (Ci::NoRuns, _) => "   No workflow ran on this commit.",
            (_, Ci::NoRuns) => "   Not known: this commit's CI history may have expired.",
            // The list holds them all; other checks can still have run
            // (NEX-333).
            _ if d.complete && d.settled => "   No workflow ran on this commit.",
            // Both were read, but its runs can have appeared since (#663).
            _ if d.complete => match d.landed_at_ms {
                Some(at) if now_ms - at < RUNS_APPEAR_MS => {
                    "   No run yet · runs can start for 10 minutes after the landing"
                }
                _ => "   No run when last read · not read since · r syncs",
            },
            _ if d.beyond_list() => "   The runs list does not reach this commit · o opens it",
            _ => "   Runs not read yet · r syncs",
        }
    }

    fn heads(c: Columns, t: &Theme) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let mut text = format!(
            "{}{}{}",
            " ".repeat(LEAD),
            cell("RUN", c.name, ell),
            cell("STATE", c.state, ell)
        );
        if c.time > 0 {
            text.push_str(&right("TIME", c.time, ell));
        }
        if c.event > 0 {
            text.push_str(&format!("  {}", cell("EVENT", c.event, ell)));
        }
        Line::styled(text.trim_end().to_owned(), t.faint)
    }

    fn run_line(
        r: &WorkflowRun,
        as_of_ms: Option<i64>,
        c: Columns,
        chosen: bool,
        t: &Theme,
    ) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let (glyph, style) = checks::mark(r.outcome(), t);
        let cursor = if chosen { t.icons.cursor } else { " " };
        let mut spans = vec![
            Span::styled(format!("{cursor} "), t.accent),
            Span::styled(glyph, style),
            Span::raw(" "),
            Span::raw(cell(&clean(&r.name), c.name, ell)),
            Span::styled(cell(&word(r), c.state, ell), style),
        ];
        if c.time > 0 {
            // Blank when the host gave no times: never a guess.
            let took = r.took_ms(as_of_ms).map_or_else(String::new, duration);
            spans.push(Span::raw(right(&took, c.time, ell)));
        }
        if c.event > 0 {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(cell(&clean(&r.event), c.event, ell), t.muted));
        }
        Line::from(spans)
    }
}

impl RunsView {
    /// A failing job, under its run and in its columns. The event is the
    /// run's.
    fn job_line(j: &JobInfo, c: Columns, chosen: bool, t: &Theme) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let (glyph, style) = checks::mark(Outcome::Failed, t);
        let cursor = if chosen { t.icons.cursor } else { " " };
        let mut spans = vec![
            Span::styled(format!("{cursor} "), t.accent),
            Span::raw(" ".repeat(INDENT)),
            Span::styled(glyph, style),
            Span::raw(" "),
            Span::raw(cell(&clean(&j.name), c.name.saturating_sub(INDENT), ell)),
            Span::styled(cell(&job_word(j), c.state, ell), style),
        ];
        if c.time > 0 {
            // Blank when the host gave no times: never a guess.
            let took = j.took_ms().map_or_else(String::new, duration);
            spans.push(Span::raw(right(&took, c.time, ell)));
        }
        Line::from(spans)
    }

    /// Why a failing run shows no job: never an empty list.
    fn no_jobs_line(
        jobs: Option<&RunJobs>,
        (failed, not_final): (bool, bool),
        t: &Theme,
    ) -> Line<'static> {
        let why = match jobs {
            None if failed => "failing jobs not known: the read failed · enter reads again",
            None if not_final => "failing jobs not known: read, not final · enter reads again",
            None => "failing jobs not known: not read yet",
            Some(j) if j.total == 0 => "no job ran",
            Some(_) => "no failing job in this attempt",
        };
        Line::styled(format!("{}{why}", " ".repeat(LEAD + INDENT)), t.muted)
    }
}

impl Component for RunsView {
    fn name(&self) -> &'static str {
        NAME
    }

    fn keymap(&self) -> &'static [Entry] {
        if self.beyond_list() {
            BEYOND_KEYS
        } else if self.chosen_job().is_some() {
            JOB_KEYS
        } else {
            KEYS
        }
    }

    fn take_message(&mut self) -> Option<Message> {
        self.note.take()
    }

    fn take_action(&mut self) -> Option<Action> {
        self.opens.take()
    }

    /// The wait label's next step, while the first read is on its way.
    fn next_frame_ms(&self, now_ms: i64, _theme: &Theme) -> Option<i64> {
        (self.data.is_none() && self.error.is_none())
            .then(|| self.wait.next_frame_ms(now_ms))
            .flatten()
    }

    /// How old the runs are: the repo's last landed sync.
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        Fresh {
            at_ms: self.data.as_ref().and_then(|d| d.synced_at_ms),
            reading: self.reading || self.asked.is_some(),
            connecting: false,
            failed: self.error.as_ref().map(|_| READ_FAILED).or_else(|| {
                self.data
                    .as_ref()
                    .filter(|d| d.sync_failed)
                    .map(|_| SYNC_FAILED)
            }),
            stale_after_ms: feeds_stale_after_ms(),
            ended_ms: None,
            no_age: self.data.as_ref().map(|_| "not synced yet"),
            no_age_short: Some("not synced yet"),
        }
        .line(ctx)
    }

    fn available(&self, index: usize) -> bool {
        match index {
            MOVE | PAGE | ENDS => self.chosen().is_some(),
            BROWSE => self.chosen().is_some() || self.beyond_list(),
            LOG => self.opens_a_log(),
            _ => true,
        }
    }

    /// Enter on a run that passed says why it opens nothing.
    fn answers(&self, index: usize) -> bool {
        index == LOG && self.chosen().is_some()
    }

    /// Enter keeps its cell on such a run while another run can use it.
    fn reserved(&self, index: usize) -> bool {
        self.answers(index) && self.runs().iter().any(may_have_failed)
    }

    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::new(format!("{} runs", self.short())))
    }

    /// How many runs, and how many fail and run now (NEX-291).
    fn facts(&self, ctx: &Ctx<'_>) -> Vec<Fact> {
        // A list that does not reach the landing can miss runs: its
        // counts are not facts.
        let known = self
            .data
            .as_ref()
            .filter(|d| d.complete && (!d.runs.is_empty() || d.ci_at(ctx.now_ms) == Ci::NoRuns));
        let Some(d) = known else {
            return ["runs", "failing", "running"]
                .map(|l| Fact::new(l, NOT_KNOWN))
                .to_vec();
        };
        let count = |o: Outcome| d.runs.iter().filter(|r| r.outcome() == o).count();
        vec![
            Fact::new("runs", d.runs.len().to_string()),
            Fact::new("failing", count(Outcome::Failed).to_string()),
            Fact::new("running", count(Outcome::Running).to_string()),
        ]
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::LandingRuns {
            repo: self.repo.clone(),
            oid: self.oid.clone(),
        })
    }

    /// A world sync stored new runs.
    fn on_events_changed(&self) -> Option<Command> {
        self.reopen()
    }

    fn waiting(&self) -> bool {
        self.asked.is_some_and(|a| a.open)
    }

    /// Back on top: another view's read can have replaced the one on its
    /// way, and an answer that came while it was hidden opens nothing.
    fn came_back(&mut self) {
        if let Some(a) = self.asked.take() {
            self.read.remove(&(a.run_id, a.attempt));
        }
        self.opens = None;
    }

    /// The jobs of the next failing run whose jobs are not stored
    /// (NEX-304): one at a time, at most `JOBS_PER_VISIT` a visit, and
    /// none after a read that failed. First the rows, when the cache holds
    /// a newer attempt than they do.
    fn wants_read_next(&mut self) -> Option<Command> {
        if std::mem::take(&mut self.reread) {
            return self.reopen();
        }
        if self.asked.is_some() || self.jobs_error.is_some() || self.read.len() >= JOBS_PER_VISIT {
            return None;
        }
        let (run_id, attempt) = self
            .rows
            .iter()
            .filter(|r| matches!(r, Row::NoJobs(_, None)))
            .filter_map(|r| self.runs().get(r.run()))
            .map(|r| (r.run_id, r.attempt))
            .find(|key| !self.read.contains(key))?;
        self.read.insert((run_id, attempt));
        Some(self.ask(run_id, attempt, false))
    }

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        match (index, key.code) {
            (MOVE | ENDS | PAGE, code) => {
                let at = self.list.moved(code, self.rows.len(), self.kind());
                self.go(at);
            }
            // New data comes back through `on_events_changed`.
            (SYNC, _) => return Action::Send(Command::SyncEvents),
            (BROWSE, _) => {
                let repo = self.repo.clone();
                return Action::Send(Command::Browse(match self.chosen() {
                    Some(r) => Page::Run {
                        repo,
                        run_id: r.run_id,
                        job: self.chosen_job().map(|(j, at)| j.failed[at].id),
                    },
                    None => Page::Commit {
                        repo,
                        oid: self.oid.clone(),
                    },
                }));
            }
            (LOG, _) => {
                let Some(r) = self.chosen().cloned() else {
                    return Action::Consumed;
                };
                let name = clean(&r.name);
                let stored = self.data.as_ref().and_then(|d| d.jobs_of(r.run_id));
                if let Some(jobs) = stored.cloned() {
                    let at = self.chosen_job().map_or(0, |(_, at)| at);
                    if let Some(log) = self.open_log(&r, &jobs, JobList::Final, at) {
                        return log;
                    }
                } else if !may_have_failed(&r) {
                    let state = word(&r);
                    self.note = Some(Message::info(format!(
                        "no failing job: {name} is {state} · o opens the run"
                    )));
                } else {
                    let key = (r.run_id, r.attempt);
                    let on_its_way = self.asked.map(|a| ((a.run_id, a.attempt), a.open));
                    if on_its_way != Some((key, true)) {
                        // It takes the place of another run's read, or of
                        // its own in the background: the user waits now.
                        if let Some((other, _)) = on_its_way.filter(|(k, _)| *k != key) {
                            self.read.remove(&other);
                        }
                        self.note = Some(Message::info(format!("reading the jobs of {name}")));
                        return Action::Send(self.ask(key.0, key.1, true));
                    }
                }
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            // Only the answer to this view's own request (NEX-149).
            Update::LandingRuns(d) if d.repo == self.repo && d.oid == self.oid => self.take(d),
            Update::LandingRunsFailed { repo, oid, message }
                if *repo == self.repo && *oid == self.oid =>
            {
                self.error = Some(message.clone());
            }
            Update::RunJobs {
                repo,
                run_id,
                attempt,
                jobs,
                list,
            } if *repo == self.repo => {
                let key = (*run_id, *attempt);
                if let Some(asked) = self.asked.take_if(|a| (a.run_id, a.attempt) == key) {
                    self.failed.remove(&key);
                    self.jobs_came(asked, jobs, *list);
                }
            }
            Update::RunJobsFailed {
                repo,
                run_id,
                attempt,
                message,
            } if *repo == self.repo
                && self
                    .asked
                    .is_some_and(|a| (a.run_id, a.attempt) == (*run_id, *attempt)) =>
            {
                self.asked = None;
                self.failed.insert((*run_id, *attempt));
                let name = self
                    .runs()
                    .iter()
                    .find(|r| r.run_id == *run_id)
                    .map_or_else(|| "this run".to_owned(), |r| clean(&r.name));
                self.jobs_error = Some(format!("cannot read the jobs of {name}: {message}"));
            }
            Update::Reading(r) => self.reading = r.feeds,
            _ => {}
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let cols = usize::from(area.width.max(1));
        // A long line goes on under its own indent (NEX-259).
        let head: Vec<Line<'static>> = self
            .header(ctx)
            .iter()
            .flat_map(|l| wrap_indented(l, cols))
            .collect();
        let head_h = u16::try_from(head.len() + 1).unwrap_or(u16::MAX);
        let [top, body] =
            Layout::vertical([Constraint::Length(head_h), Constraint::Fill(1)]).areas(area);
        frame.render_widget(Paragraph::new(head), top);
        let t = ctx.theme;
        let Some(d) = &self.data else {
            return;
        };
        if d.runs.is_empty() {
            frame.render_widget(
                crate::components::text::Row(Line::styled(Self::empty(d, ctx.now_ms), t.muted)),
                body,
            );
            return;
        }
        let c = Columns::at(usize::from(body.width), self.names, self.words);
        let [heads, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
        frame.render_widget(crate::components::text::Row(Self::heads(c, t)), heads);
        let height = usize::from(body.height);
        let window = self
            .list
            .window(height, self.rows.len(), self.kind(), |_| 1);
        let first = window.start;
        let lines: Vec<Line> = window
            .map(|at| (at, self.rows[at]))
            .map(|(at, row)| {
                let chosen = at == self.list.at();
                let line = match row {
                    Row::Run(r) => Self::run_line(&d.runs[r], d.synced_at_ms, c, chosen, t),
                    Row::Job(_, jobs, j) => Self::job_line(&d.jobs[jobs].failed[j], c, chosen, t),
                    Row::NoJobs(r, jobs) => {
                        let key = (d.runs[r].run_id, d.runs[r].attempt);
                        let why = (self.failed.contains(&key), self.not_final.contains(&key));
                        Self::no_jobs_line(jobs.map(|p| &d.jobs[p]), why, t)
                    }
                };
                if chosen {
                    ctx.select_row(body, at - first);
                    line.style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }
}
