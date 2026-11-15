//! A landing's workflow runs (NEX-290): Enter or `C` on a landed commit
//! with no PR, or `C` on a red one. The newest run of each workflow, from the cache, worst
//! first. Enter on a run that did not pass reads its jobs and opens the
//! failing job's log, so a red direct push ends in ngt, not in the
//! browser. A PR's checks have their own view (`ci.rs`): they are job
//! rows of a PR's detail; these are run rows of a commit.

use std::cell::Cell;
use std::sync::Arc;

use crossterm::event::KeyCode;
use jiff::tz::TimeZone;
use ngt_core::checks::Outcome;
use ngt_core::landed::{Ci, LandingRuns, WorkflowRun};
use ngt_core::rerun::JobInfo;
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::checks;
use super::landed::TITLE_MIN;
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

const MOVE: usize = 0;
const LOG: usize = 1;
const PAGE: usize = 2;
const ENDS: usize = 3;
const SYNC: usize = 4;
const BROWSE: usize = 5;

/// The cursor, a space, the run's mark and a space.
const LEAD: usize = 4;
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

pub struct RunsView {
    repo: String,
    oid: String,
    /// The commit's first line: host text.
    title: String,
    data: Option<Arc<LandingRuns>>,
    /// The widest name and state of the rows, in cells.
    names: usize,
    words: usize,
    /// The first row on screen, and the chosen run's row.
    top: usize,
    sel: usize,
    page: Cell<usize>,
    /// The last read of the cache failed: why. Rows read before stay.
    error: Option<String>,
    /// The first read on its way.
    wait: super::status::Wait,
    /// My world's sync runs now.
    reading: bool,
    note: Option<Message>,
    /// The run whose jobs Enter asked for, until they come.
    asked: Option<u64>,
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
            names: 0,
            words: "STATE".len(),
            top: 0,
            sel: 0,
            page: Cell::new(20),
            error: None,
            wait: super::status::Wait::default(),
            reading: false,
            note: None,
            asked: None,
            jobs_error: None,
            opens: None,
            tz,
        }
    }

    fn runs(&self) -> &[WorkflowRun] {
        self.data.as_ref().map_or(&[], |d| d.runs.as_slice())
    }

    fn chosen(&self) -> Option<&WorkflowRun> {
        self.runs().get(self.sel)
    }

    /// A sync came after the landing, and its list does not reach it.
    fn beyond_list(&self) -> bool {
        self.data.as_ref().is_some_and(|d| d.beyond_list())
    }

    fn short(&self) -> String {
        self.oid.chars().take(7).collect()
    }

    fn select(&mut self, to: usize) {
        self.sel = to.min(self.runs().len().saturating_sub(1));
        let page = self.page.get().max(1);
        if self.sel < self.top {
            self.top = self.sel;
        } else if self.sel >= self.top + page {
            self.top = self.sel + 1 - page;
        }
    }

    /// New rows; the cursor stays on its run if it is still there.
    fn take(&mut self, data: &Arc<LandingRuns>) {
        let keep = self.chosen().map(|r| r.run_id);
        self.names = data
            .runs
            .iter()
            .map(|r| width(&clean(&r.name)))
            .max()
            .unwrap_or(0);
        self.words = data
            .runs
            .iter()
            .map(|r| width(&word(r)))
            .chain(["STATE".len()])
            .max()
            .unwrap_or(0);
        self.data = Some(Arc::clone(data));
        self.error = None;
        self.wait.end();
        let at = keep
            .and_then(|id| data.runs.iter().position(|r| r.run_id == id))
            .unwrap_or(0);
        self.select(at);
    }

    /// The jobs Enter asked for came: open the failing job's log.
    fn jobs_came(&mut self, run_id: u64, jobs: &[JobInfo]) {
        let Some(run) = self.runs().iter().find(|r| r.run_id == run_id) else {
            return;
        };
        let name = clean(&run.name);
        let failed: Vec<&JobInfo> = jobs.iter().filter(|j| j.failed()).collect();
        match failed.first() {
            Some(job) => {
                let check = job.check(&run.name, &run.event);
                let log = super::log::LogView::of_landing(
                    self.repo.clone(),
                    self.oid.clone(),
                    run_id,
                    job.id,
                    check,
                    failed.len() - 1,
                    self.tz.clone(),
                );
                self.opens = Some(Action::Push(Box::new(log)));
            }
            // A run that fails before it starts has no job: a bad
            // workflow file, for example.
            None if jobs.is_empty() => {
                self.note = Some(Message::info(format!(
                    "no job ran in {name} · o opens the run"
                )));
            }
            // Its newest attempt can have passed since the last sync.
            None => {
                self.note = Some(Message::info(format!(
                    "no failing job in the newest attempt of {name} · r syncs · o opens the run"
                )));
            }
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
            _ if d.complete => "   No workflow ran on this commit.",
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

impl Component for RunsView {
    fn name(&self) -> &'static str {
        NAME
    }

    fn keymap(&self) -> &'static [Entry] {
        if self.beyond_list() {
            BEYOND_KEYS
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
            LOG => self.chosen().is_some_and(may_have_failed),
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
        self.asked.is_some()
    }

    /// Back on top: an answer that came while it was hidden was dropped.
    fn came_back(&mut self) {
        self.asked = None;
        self.opens = None;
    }

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        let page = self.page.get().max(1);
        match (index, key.code) {
            (MOVE, KeyCode::Char('k') | KeyCode::Up) => self.select(self.sel.saturating_sub(1)),
            (MOVE, _) => self.select(self.sel + 1),
            (PAGE, KeyCode::PageUp) => self.select(self.sel.saturating_sub(page)),
            (PAGE, _) => self.select(self.sel + page),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.select(0),
            (ENDS, _) => self.select(usize::MAX),
            // New data comes back through `on_events_changed`.
            (SYNC, _) => return Action::Send(Command::SyncEvents),
            (BROWSE, _) => {
                let repo = self.repo.clone();
                return Action::Send(Command::Browse(match self.chosen() {
                    Some(r) => Page::Run {
                        repo,
                        run_id: r.run_id,
                        job: None,
                    },
                    None => Page::Commit {
                        repo,
                        oid: self.oid.clone(),
                    },
                }));
            }
            (LOG, _) => {
                let Some(r) = self.chosen() else {
                    return Action::Consumed;
                };
                let (run_id, name) = (r.run_id, clean(&r.name));
                if !may_have_failed(r) {
                    let state = word(r);
                    self.note = Some(Message::info(format!(
                        "no failing job: {name} is {state} · o opens the run"
                    )));
                } else if self.asked != Some(run_id) {
                    self.asked = Some(run_id);
                    self.jobs_error = None;
                    self.note = Some(Message::info(format!("reading the jobs of {name}")));
                    return Action::Send(Command::RunJobs {
                        repo: self.repo.clone(),
                        run_id,
                    });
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
            Update::RunJobs { repo, run_id, jobs }
                if *repo == self.repo && self.asked == Some(*run_id) =>
            {
                self.asked = None;
                self.jobs_came(*run_id, jobs);
            }
            Update::RunJobsFailed {
                repo,
                run_id,
                message,
            } if *repo == self.repo && self.asked == Some(*run_id) => {
                self.asked = None;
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
            frame.render_widget(Line::styled(Self::empty(d, ctx.now_ms), t.muted), body);
            return;
        }
        let c = Columns::at(usize::from(body.width), self.names, self.words);
        let [heads, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
        frame.render_widget(Self::heads(c, t), heads);
        let height = usize::from(body.height);
        self.page.set(height.max(1));
        // The chosen row stays in view even if the body shrank.
        let first = if self.sel >= self.top + height {
            self.sel + 1 - height.max(1)
        } else {
            self.top
        };
        let lines: Vec<Line> = d
            .runs
            .iter()
            .enumerate()
            .skip(first)
            .take(height)
            .map(|(at, r)| {
                let chosen = at == self.sel;
                let line = Self::run_line(r, d.synced_at_ms, c, chosen, t);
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
