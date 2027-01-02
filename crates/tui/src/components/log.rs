//! A finished job's log (NEX-31): `l` or Enter on a job in the CI view. A
//! failed job's log opens at the first error (founder's choice): the first
//! line a runner or a tool marked, which is the cause, not the closing
//! "exit code 1". Any other job's log opens at its end: its marked lines
//! can be quoted text (a PR body a workflow prints), not a failure.
//! `n`/`N` go between errors, `t` shows the lines' times, `G` goes to the
//! end. `/` (NEX-413) shows only the lines that hold a text, as the
//! diff's `/` shows only the hunks with a match: one literal text with
//! smart case; `n`/`N` then go between the errors it shows, and Esc
//! shows the whole log again with the same line on top. At most the
//! log's last 4 MiB are read; the header says what was
//! left out. A job that still runs has no log yet, and it says so. From a
//! landing's runs (NEX-290) it names the commit and the run, not a PR, and
//! `{` and `}` step between the run's failing jobs (NEX-304).

use std::cell::Cell;
use std::sync::Arc;

use crossterm::event::KeyCode;
use gic_core::cache::CheckRecord;
use gic_core::ci_log::{Kind, LogRows};
use gic_core::complete::Values;
use gic_core::landed::WorkflowRun;
use gic_core::rerun::{JobInfo, JobList};
use gic_core::session::{Command, Update};
use gic_core::web::Page;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::filter_line::{self, FilterLine};
use super::status::{Message, NOT_KNOWN};
use super::text::{clean, fit, prefix, span_width, visible, width, wrap_line};
use super::{Component, Ctx, Fact};
use crate::action::Action;
use crate::event::AppEvent;
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::subject::{PrAt, Subject};

pub const NAME: &str = "Log";

const KEYS: &[Entry] = &[
    Entry {
        keys: &[
            Key::char('j'),
            Key::plain(KeyCode::Down),
            Key::char('k'),
            Key::plain(KeyCode::Up),
        ],
        hint: "j/k",
        label: "scroll",
        priority: 1,
        group: Group::Navigate,
        short: "scroll",
    },
    Entry {
        keys: &[Key::char('n'), Key::char('N')],
        hint: "n/N",
        label: "next/previous error",
        priority: 1,
        group: Group::Navigate,
        short: "errors",
    },
    Entry {
        keys: &[Key::char('t')],
        hint: "t",
        label: "times",
        priority: 2,
        group: Group::View,
        short: "times",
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
        label: "start/end",
        priority: 2,
        group: Group::Navigate,
        short: "ends",
    },
    Entry {
        keys: &[Key::char('h'), Key::char('l'), Key::char('0')],
        hint: "h/l/0",
        label: "left/right/back",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "sideways",
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        // It reads the log from GitHub again: "sync", as every `r` that
        // asks the host (NEX-231, docs/specs/keys.md).
        label: "sync",
        priority: 3,
        group: Group::View,
        short: "sync",
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 4,
        group: Group::Act,
        short: "browser",
    },
    // NEX-413: the diff's `/`, one literal text: log lines hold `::`,
    // `-` and `:`, which are no terms here.
    Entry {
        keys: &[Key::char('/')],
        hint: "/",
        label: "filter",
        priority: 1,
        group: Group::View,
        short: "filter",
    },
    Entry {
        keys: &[Key::plain(KeyCode::Esc)],
        hint: "esc",
        label: "clear filter",
        priority: 0,
        group: Group::Navigate,
        short: "clear filter",
    },
    Entry {
        keys: &[Key::char('{'), Key::char('}')],
        hint: "{/}",
        label: "previous/next failing job",
        priority: 1,
        group: Group::Navigate,
        short: "jobs",
    },
    crate::keys::COPY,
];

const SCROLL: usize = 0;
const ERRORS: usize = 1;
const TIMES: usize = 2;
const PAGE: usize = 3;
const ENDS: usize = 4;
const SIDEWAYS: usize = 5;
const READ: usize = 6;
const BROWSE: usize = 7;
const FILTER: usize = 8;
const CLEAR: usize = 9;
const JOBS: usize = 10;

/// Cells a sideways step moves.
const SIDE_STEP: usize = 8;
/// Lines shown above an error when the view jumps to it.
const ABOVE: usize = 3;

/// Before the next failing job's name, and the cells the name needs.
const NEXT: &str = " · next: ";
const NEXT_MIN: usize = 6;

/// What the job belongs to: where `o` goes, and what the header names.
enum Source {
    Pr(u64),
    /// A landing's run, with its failing jobs (NEX-304) and which of them
    /// shows. `list`: whether these are all of them.
    Landing {
        oid: String,
        run_id: u64,
        workflow: String,
        event: String,
        jobs: Vec<JobInfo>,
        at: usize,
        list: JobList,
    },
}

/// The most lines of the head an error's text takes.
const ERROR_LINES: usize = 3;

pub struct LogView {
    repo: String,
    source: Source,
    job_id: u64,
    check: CheckRecord,
    log: Option<Arc<LogRows>>,
    error: Option<String>,
    not_ready: bool,
    /// A read of the log runs (NEX-157): from the open, and after `r`.
    reading: bool,
    top: usize,
    /// The row the screen ends at, whatever the height: render places
    /// it. `usize::MAX` is the log's end.
    ends_at: Option<usize>,
    left: usize,
    /// The error the view last went to, as an index into `log.errors`.
    at_error: Option<usize>,
    times: bool,
    page: Cell<usize>,
    tz: TimeZone,
    /// The `/` filter (NEX-413).
    query: Option<filter_line::Literal>,
    /// While `/` filters: the rows that hold its text, in order. `top`
    /// and `ends_at` then count these rows, not the log's.
    shown: Option<Vec<usize>>,
    /// While `/` filters: the errors it shows, as indexes into
    /// `log.errors`, in order. `n`/`N` go between these.
    shown_errors: Vec<usize>,
    note: Option<Message>,
    /// The job to read after the next frame: the last of a burst of `}`.
    asks: Option<u64>,
    /// The job read before, with its log, for the step back to it.
    kept: Option<(u64, Arc<LogRows>)>,
}

impl LogView {
    /// `check` is a GitHub Actions job: its key is `run:<job ID>`.
    pub fn new(repo: String, number: u64, job_id: u64, check: CheckRecord, tz: TimeZone) -> Self {
        Self::of(repo, Source::Pr(number), job_id, check, tz)
    }

    /// Job `at` of the failing jobs of a landing's run, and whether they
    /// are all of them.
    pub fn of_landing(
        repo: String,
        oid: String,
        run: &WorkflowRun,
        (jobs, list): (Vec<JobInfo>, JobList),
        at: usize,
        tz: TimeZone,
    ) -> Self {
        let job = &jobs[at];
        let (job_id, check) = (job.id, job.check(&run.name, &run.event));
        let source = Source::Landing {
            oid,
            run_id: run.run_id,
            workflow: run.name.clone(),
            event: run.event.clone(),
            jobs,
            at,
            list,
        };
        Self::of(repo, source, job_id, check, tz)
    }

    /// The next failing job of the run, or the one before (NEX-304): its
    /// log is read after the frame, so a burst of keys reads one, and the
    /// view is as it opens. The `/` filter stays.
    fn step(&mut self, forward: bool) -> Action {
        let Source::Landing {
            workflow,
            event,
            jobs,
            at,
            list,
            ..
        } = &mut self.source
        else {
            return Action::Consumed;
        };
        let to = if forward {
            Some(*at + 1).filter(|to| *to < jobs.len())
        } else {
            at.checked_sub(1)
        };
        let Some(to) = to else {
            self.note = Some(Message::info(match (forward, *list) {
                (true, JobList::Final) => "this is the last failing job",
                (true, JobList::Running) => "no later failing job read yet: the run still runs",
                (true, _) => "no later failing job read: the list is not final",
                (false, _) => "this is the first failing job",
            }));
            return Action::Consumed;
        };
        *at = to;
        let before = std::mem::replace(&mut self.job_id, jobs[to].id);
        self.check = jobs[to].check(workflow, event);
        let log = self.kept.take_if(|(id, _)| *id == self.job_id);
        if let Some(read) = self.log.take() {
            self.kept = Some((before, read));
        }
        self.error = None;
        self.not_ready = false;
        self.reading = log.is_none();
        self.asks = log.is_none().then_some(self.job_id);
        self.top = 0;
        self.ends_at = None;
        self.left = 0;
        self.at_error = None;
        self.shown = None;
        self.shown_errors.clear();
        if let Some((_, log)) = log {
            self.take_log(log);
        }
        Action::Consumed
    }

    /// The log of the job shown: an ended job's log does not change.
    fn take_log(&mut self, log: Arc<LogRows>) {
        self.reading = false;
        self.log = Some(log);
        self.ends_at = None;
        self.error = None;
        self.not_ready = false;
        // A filter stays on a log read again (`r`).
        if self.query.is_some() {
            self.refilter();
        }
        self.place();
    }

    fn of(repo: String, source: Source, job_id: u64, check: CheckRecord, tz: TimeZone) -> Self {
        Self {
            repo,
            source,
            job_id,
            check,
            log: None,
            error: None,
            not_ready: false,
            reading: true,
            top: 0,
            ends_at: None,
            left: 0,
            at_error: None,
            times: false,
            page: Cell::new(20),
            tz,
            query: None,
            shown: None,
            shown_errors: Vec::new(),
            note: None,
            asks: None,
            kept: None,
        }
    }

    /// The rows the view shows: those `/` keeps, else the whole log's.
    fn rows(&self) -> usize {
        match &self.shown {
            Some(shown) => shown.len(),
            None => self.log.as_ref().map_or(0, |l| l.rows.len()),
        }
    }

    /// The log row at place `at` of the rows shown.
    fn row_at(&self, at: usize) -> Option<usize> {
        match &self.shown {
            Some(shown) => shown.get(at).copied(),
            None => Some(at).filter(|&r| r < self.log.as_ref().map_or(0, |l| l.rows.len())),
        }
    }

    /// The place of log row `row` among the rows shown; for a row `/`
    /// hides, the place of the next row it shows.
    fn place_of(&self, row: usize) -> usize {
        match &self.shown {
            Some(shown) => shown.partition_point(|&r| r < row),
            None => row,
        }
    }

    /// The log row on top of the screen, as the last frame drew it.
    fn row_on_top(&self) -> Option<usize> {
        let top = match self.ends_at {
            Some(row) => self.top_ending_at(row, self.page.get().max(1)),
            None => self.top,
        };
        self.row_at(top.min(self.rows().saturating_sub(1)))
    }

    /// Filter the rows again (NEX-413), by the diff's rule (NEX-296): a
    /// new text puts its first match on top; with no filter (Esc), the
    /// line on top stays on top. Core made the log's texts off the UI
    /// loop; a key searches them once (`LogRows::rows_with`).
    fn refilter(&mut self) {
        let on_top = self.row_on_top();
        self.shown = None;
        self.shown_errors.clear();
        let text = self
            .query
            .as_ref()
            .filter(|q| !q.applied().is_empty())
            .map(FilterLine::text);
        if let (Some(text), Some(log)) = (text, &self.log) {
            let shown = log.rows_with(text);
            self.shown_errors = log
                .errors
                .iter()
                .enumerate()
                .filter(|(_, e)| shown.binary_search(e).is_ok())
                .map(|(i, _)| i)
                .collect();
            self.shown = Some(shown);
        }
        self.ends_at = None;
        self.top = match (&self.shown, on_top) {
            (None, Some(row)) => row,
            _ => 0,
        };
        self.scroll_to(self.top);
    }

    /// A step of the `/` filter: filter again when its text changed.
    fn filter_step(&mut self, step: filter_line::Step) -> Action {
        match step {
            filter_line::Step::Changed => self.refilter(),
            filter_line::Step::Cleared => {
                self.query = None;
                self.refilter();
            }
            // No cursor here: ↑ and ↓ scroll, as `k` and `j`.
            filter_line::Step::Move(code) => {
                self.settle();
                if code == KeyCode::Up {
                    self.scroll_to(self.top.saturating_sub(1));
                } else {
                    self.scroll_to(self.top + 1);
                }
            }
            filter_line::Step::Kept => {}
        }
        Action::Consumed
    }

    /// Keys move from where the view is; the last frame knew the height.
    fn settle(&mut self) {
        if let Some(row) = self.ends_at.take() {
            self.top = self.top_ending_at(row, self.page.get().max(1));
        }
    }

    /// The errors `n`/`N` go between: those `/` shows, else all, as
    /// indexes into `log.errors`.
    fn errors_shown(&self) -> usize {
        match &self.shown {
            Some(_) => self.shown_errors.len(),
            None => self.log.as_ref().map_or(0, |l| l.errors.len()),
        }
    }

    /// The `k`th error `n`/`N` go between, as an index into `log.errors`.
    fn error_shown(&self, k: usize) -> usize {
        match &self.shown {
            Some(_) => self.shown_errors[k],
            None => k,
        }
    }

    /// The place of error `i` (an index into `log.errors`) among the
    /// errors `n`/`N` go between; for an error `/` hides, the next one's.
    fn error_place(&self, i: usize) -> usize {
        match &self.shown {
            Some(_) => self.shown_errors.partition_point(|&e| e < i),
            None => i,
        }
    }

    fn last_top(&self) -> usize {
        self.rows().saturating_sub(self.page.get().max(1))
    }

    fn scroll_to(&mut self, top: usize) {
        self.top = top.min(self.last_top());
    }

    /// The first row drawn when the screen of `height` rows ends at `row`.
    fn top_ending_at(&self, row: usize, height: usize) -> usize {
        let rows = self.rows();
        (row.min(rows.saturating_sub(1)) + 1)
            .saturating_sub(height)
            .min(rows.saturating_sub(height))
    }

    /// Show error `i` (an index into the log's errors) near the top. The
    /// runner's "exit code" line goes at the bottom: its cause is the
    /// output above it, as GitHub's own log page shows it.
    fn go_to_error(&mut self, i: usize) {
        let Some(log) = self.log.clone() else {
            return;
        };
        let Some(row) = log.errors.get(i).copied() else {
            return;
        };
        self.at_error = Some(i);
        let at = self.place_of(row);
        if log.only_exit_code(row) {
            self.ends_at = Some(at);
        } else {
            self.ends_at = None;
            self.scroll_to(at.saturating_sub(ABOVE));
        }
    }

    /// Where a new log opens: a failed job's first error (the first one
    /// `/` shows), else the end.
    fn place(&mut self) {
        let failed = gic_core::checks::outcome(&self.check) == gic_core::checks::Outcome::Failed;
        if failed && self.errors_shown() > 0 {
            self.go_to_error(self.error_shown(0));
        } else {
            self.at_error = None;
            self.ends_at = Some(usize::MAX);
        }
    }

    /// The job ended, as gic last read it.
    fn ended(&self) -> bool {
        self.check.status.as_deref() == Some("COMPLETED")
    }

    fn local_time(&self, time: &str) -> String {
        time.parse::<Timestamp>().map_or_else(
            |_| "--:--:--".into(),
            |t| {
                t.to_zoned_datetime(self.tz.clone())
                    .strftime("%H:%M:%S")
                    .to_string()
            },
        )
    }

    fn header(&self, cols: usize, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let workflow = self
            .check
            .workflow
            .as_deref()
            .map_or(String::new(), |w| format!(" · {}", clean(w)));
        let whence = match &self.source {
            Source::Pr(number) => format!("{}#{number}{workflow}", self.repo),
            Source::Landing { oid, .. } => format!("{}@{:.7}{workflow}", self.repo, oid),
        };
        let mut head = vec![
            Span::styled(format!(" {} ", clean(&self.check.name)), t.title),
            Span::styled(whence, t.muted),
        ];
        if let Source::Landing { jobs, at, list, .. } = &self.source
            && (jobs.len() > 1 || *list != JobList::Final)
        {
            let so_far = match list {
                JobList::Final => "",
                JobList::Running => " so far",
                _ => " so far · the list is not final",
            };
            head.push(Span::styled(
                format!(" · failing job {} of {}{so_far}", at + 1, jobs.len()),
                t.alert,
            ));
            // Its name takes what is free on the row.
            let used: usize = head.iter().map(span_width).sum();
            let room = cols.saturating_sub(used + width(NEXT));
            if let Some(next) = jobs.get(at + 1).filter(|_| room >= NEXT_MIN) {
                let name = fit(&next.name, room, t.icons.ellipsis);
                let name = name.trim_end();
                head.push(Span::styled(format!("{NEXT}{name}"), t.muted));
            }
        }
        let mut out = vec![Line::from(head)];
        // Whether the log is read, and why not, is in the app's header
        // (NEX-157); what to do about a running job stays here.
        if self.not_ready && self.ended() {
            out.push(Line::styled(" GitHub has no log for this job.", t.warn));
        } else if self.not_ready {
            out.push(Line::styled(
                " The job still runs: GitHub writes its log when it ends. r syncs.",
                t.warn,
            ));
        } else if let Some(e) = &self.error {
            out.push(super::form::failed(&format!("cannot read the log: {e}"), t));
        }
        let Some(log) = &self.log else {
            return out;
        };
        // While `/` hides the error the view went to, the header does not
        // name it (NEX-413).
        let at_error = self
            .at_error
            .filter(|i| self.shown.is_none() || self.shown_errors.binary_search(i).is_ok());
        let errors = match (log.errors.len(), at_error) {
            (0, _) => "no error marked".to_owned(),
            (n, Some(i)) => format!("error {} of {n}", i + 1),
            (n, None) => format!("{n} errors marked"),
        };
        let mut spans = vec![Span::raw(format!(" {} lines · {errors}", log.rows.len()))];
        if log.skipped > 0 {
            let mb = |b: u64| format!("{:.1} MB", b as f64 / 1_000_000.0);
            spans.push(Span::styled(
                format!(
                    " · the first {} of {} were not read",
                    mb(log.skipped),
                    mb(log.total)
                ),
                t.warn,
            ));
        }
        out.push(Line::from(spans));
        // An error wider than the screen: its end names the file and the
        // line (`panicked at src/auth.rs:118:9`), so the head shows it
        // whole, up to `ERROR_LINES`.
        let text = at_error
            .and_then(|i| log.rows.get(*log.errors.get(i)?))
            .map(|row| row.text.trim())
            .filter(|text| width(text) > cols.saturating_sub(2));
        if let Some(text) = text {
            let room = cols.saturating_sub(2).max(1);
            let whole = fit(text, room * ERROR_LINES, t.icons.ellipsis);
            out.extend(
                super::text::wrap(whole.trim_end(), room)
                    .into_iter()
                    .take(ERROR_LINES)
                    .map(|part| Line::styled(format!(" {part}"), t.alert)),
            );
        }
        out
    }

    /// `text` (a row's text from char `left`, as `visible` cuts it) in
    /// `room` cells, as `fit` puts it, with the `/` filter's matches
    /// marked (NEX-413), by the diff's rule and in its style. A match cut
    /// by the screen's edge is not marked.
    fn marked(
        &self,
        text: &str,
        room: usize,
        style: ratatui::style::Style,
        ctx: &Ctx<'_>,
    ) -> Vec<Span<'static>> {
        let t = ctx.theme;
        let fitted = fit(text, room, t.icons.ellipsis);
        let query = self.query.as_ref().map(FilterLine::text).unwrap_or("");
        if self.shown.is_none() || query.trim().is_empty() {
            return vec![Span::styled(fitted, style)];
        }
        // The chars `fit` keeps of `text`: all of it, or those before the
        // ellipsis.
        let kept = if width(text) <= room {
            text.chars().count()
        } else {
            let room = room.saturating_sub(width(t.icons.ellipsis));
            prefix(text, room).0.chars().count()
        };
        let end = fitted
            .char_indices()
            .nth(kept)
            .map_or(fitted.len(), |(b, _)| b);
        let marks = gic_core::diff::find::marks_in(query, &fitted[..end]);
        if marks.is_empty() {
            return vec![Span::styled(fitted, style)];
        }
        let bytes: Vec<usize> = fitted[..end]
            .char_indices()
            .map(|(b, _)| b)
            .chain([end])
            .collect();
        let byte = |c: u32| bytes.get(c as usize).copied().unwrap_or(end);
        let mut spans = Vec::new();
        let mut from = 0;
        for (a, b) in marks {
            let (a, b) = (byte(a).max(from), byte(b).max(from));
            spans.push(Span::styled(fitted[from..a].to_owned(), style));
            spans.push(Span::styled(
                fitted[a..b].to_owned(),
                style.patch(t.matched),
            ));
            from = b;
        }
        spans.push(Span::styled(fitted[from..].to_owned(), style));
        spans
    }

    fn row_line(&self, i: usize, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let Some(row) = self.log.as_ref().and_then(|l| l.rows.get(i)) else {
            return Line::raw("");
        };
        let is_error = self
            .log
            .as_ref()
            .is_some_and(|l| l.errors.binary_search(&i).is_ok());
        let (mark, style) = match row.kind {
            _ if is_error => (t.icons.bad, t.alert),
            Kind::Warning => (t.icons.expected, t.warn),
            // A group's lines follow it: the open-group glyph, not the
            // crumb, which reads as the cursor (NEX-259).
            Kind::Group => (t.icons.unfolded, t.body),
            Kind::Command => (" ", t.muted),
            Kind::Plain | Kind::Error => (" ", ratatui::style::Style::new()),
        };
        let mut spans = Vec::new();
        let mut room = cols.saturating_sub(2);
        if self.times {
            let time = row
                .time
                .as_deref()
                .map_or_else(|| " ".repeat(8), |s| self.local_time(s));
            spans.push(Span::styled(format!("{time} "), t.muted));
            room = room.saturating_sub(9);
        }
        spans.push(Span::styled(format!("{mark} "), style));
        let shown = visible(&row.text, self.left, room);
        spans.extend(self.marked(shown, room, style, ctx));
        Line::from(spans)
    }
}

impl Component for LogView {
    fn name(&self) -> &'static str {
        NAME
    }

    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::new("log").with(clean(&self.check.name)))
    }

    /// NEX-291: the job, and the log's lines and marked errors once it is
    /// read.
    fn facts(&self, _ctx: &Ctx<'_>) -> Vec<Fact> {
        let (lines, errors) = match &self.log {
            None => (NOT_KNOWN.to_owned(), NOT_KNOWN.to_owned()),
            Some(log) => (
                // A big log is read from its end.
                if log.skipped > 0 {
                    format!("{}, start cut", log.rows.len())
                } else {
                    log.rows.len().to_string()
                },
                match log.errors.len() {
                    0 => "none marked".to_owned(),
                    n => format!("{n} marked"),
                },
            ),
        };
        vec![
            Fact::new("job", clean(&self.check.name)),
            Fact::new("lines", lines),
            Fact::new("errors", errors),
        ]
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::JobLog {
            repo: self.repo.clone(),
            job_id: self.job_id,
        })
    }

    /// `reopen` fetches the log from the host: Back reads nothing.
    fn on_back(&self) -> Option<Command> {
        None
    }

    /// The job a burst of `{` and `}` ended on (NEX-304).
    fn wants_read_next(&mut self) -> Option<Command> {
        let job_id = self.asks.take()?;
        Some(Command::JobLog {
            repo: self.repo.clone(),
            job_id,
        })
    }

    fn subject(&self) -> Subject<'_> {
        match &self.source {
            Source::Pr(number) => Subject {
                pr: Some(PrAt::Number(&self.repo, *number)),
                ..Subject::default()
            },
            Source::Landing { .. } => Subject::default(),
        }
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn take_message(&mut self) -> Option<Message> {
        self.note.take()
    }

    fn typing_hints(&self) -> Option<&'static [Entry]> {
        self.query
            .as_ref()
            .filter(|q| q.editing())
            .map(FilterLine::typing_hints)
    }

    fn typing(&self) -> bool {
        self.query.as_ref().is_some_and(FilterLine::editing)
    }

    fn handle_key(&mut self, key: crossterm::event::KeyEvent) -> Action {
        match self.query.as_mut().filter(|q| q.editing()) {
            Some(q) => {
                let step = q.key(key, &Values::default());
                self.filter_step(step)
            }
            None => crate::keys::dispatch(self, key),
        }
    }

    fn handle_paste(&mut self, text: &str) -> Action {
        match self.query.as_mut().filter(|q| q.editing()) {
            Some(q) => {
                let step = q.paste(text);
                self.filter_step(step)
            }
            None => Action::None,
        }
    }

    fn available(&self, index: usize) -> bool {
        match index {
            ERRORS => self.errors_shown() > 0,
            SCROLL | PAGE | ENDS | SIDEWAYS | TIMES | FILTER => self.log.is_some(),
            CLEAR => self.query.is_some(),
            JOBS => matches!(&self.source, Source::Landing { jobs, .. } if jobs.len() > 1),
            _ => true,
        }
    }

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        let page = self.page.get().max(1);
        self.settle();
        match (index, key.code) {
            (SCROLL, KeyCode::Char('k') | KeyCode::Up) => {
                self.scroll_to(self.top.saturating_sub(1))
            }
            (SCROLL, _) => self.scroll_to(self.top + 1),
            (PAGE, KeyCode::PageUp) => self.scroll_to(self.top.saturating_sub(page)),
            (PAGE, _) => self.scroll_to(self.top + page),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.top = 0,
            (ENDS, _) => self.ends_at = Some(usize::MAX),
            // Among the errors `/` shows (NEX-413), as landed's `n` goes
            // among the rows shown.
            (ERRORS, code) => {
                let n = self.errors_shown();
                if n > 0 {
                    let back = code == KeyCode::Char('N');
                    let next = match self.at_error {
                        Some(i) => {
                            // The place of the error the view went to, or
                            // of the next one shown when `/` hides it.
                            let at = self.error_place(i);
                            let here = at < n && self.error_shown(at) == i;
                            match (back, here) {
                                (true, _) => (at + n - 1) % n,
                                (false, true) => (at + 1) % n,
                                (false, false) => at % n,
                            }
                        }
                        None if back => n - 1,
                        None => 0,
                    };
                    self.go_to_error(self.error_shown(next));
                }
            }
            (FILTER, _) => self.query.get_or_insert_with(FilterLine::new).edit(),
            (CLEAR, _) => {
                self.query = None;
                self.refilter();
            }
            (JOBS, code) => return self.step(code == KeyCode::Char('}')),
            (TIMES, _) => self.times = !self.times,
            (SIDEWAYS, KeyCode::Char('h')) => self.left = self.left.saturating_sub(SIDE_STEP),
            (SIDEWAYS, KeyCode::Char('l')) => self.left += SIDE_STEP,
            (SIDEWAYS, _) => self.left = 0,
            (READ, _) => {
                self.error = None;
                self.not_ready = false;
                self.reading = true;
                return Action::Send(Command::JobLog {
                    repo: self.repo.clone(),
                    job_id: self.job_id,
                });
            }
            (BROWSE, _) => {
                let repo = self.repo.clone();
                return Action::Send(Command::Browse(match self.source {
                    Source::Pr(number) => Page::Checks {
                        repo,
                        number,
                        check_run: Some(self.job_id),
                    },
                    Source::Landing { run_id, .. } => Page::Run {
                        repo,
                        run_id,
                        job: Some(self.job_id),
                    },
                }));
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    /// Whether the log is read (NEX-157). A finished job's log does not
    /// change, so it has no age.
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        // The view says why.
        if self.error.is_some() {
            return Line::styled(format!(" {} log not read", t.icons.bad), t.alert);
        }
        if self.reading {
            return Line::styled(format!(" reading the log{}", t.icons.ellipsis), t.muted);
        }
        if self.not_ready {
            let words = if self.ended() {
                " no log"
            } else {
                " no log yet"
            };
            return Line::styled(words, t.muted);
        }
        // A finished job's log does not change: it has no age.
        Line::styled(" job finished", t.muted)
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::JobLog { job_id, log } if *job_id == self.job_id => {
                self.take_log(Arc::clone(log));
            }
            Update::JobLogFailed {
                job_id,
                not_ready,
                message,
            } if *job_id == self.job_id => {
                self.reading = false;
                self.not_ready = *not_ready;
                self.error = (!*not_ready).then(|| message.clone());
            }
            _ => {}
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let cols = usize::from(area.width.max(1));
        let head: Vec<Line<'static>> = self
            .header(cols, ctx)
            .iter()
            .flat_map(|l| wrap_line(l, cols))
            .collect();
        let head_h = u16::try_from(head.len() + 1).unwrap_or(u16::MAX);
        let [top, body] =
            Layout::vertical([Constraint::Length(head_h), Constraint::Fill(1)]).areas(area);
        frame.render_widget(Paragraph::new(head), top);
        let t = ctx.theme;
        // The filter's row at the bottom, as the checks' (NEX-389): what
        // it hides is always counted.
        let body = match &self.query {
            Some(q) if q.shown() => {
                let [body, row] =
                    Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(body);
                let none = Values::default();
                match &self.log {
                    Some(l) => {
                        q.render_row(frame, row, t, &none, (self.rows(), l.rows.len()));
                    }
                    None => q.render_row_uncounted(frame, row, t, &none),
                }
                body
            }
            _ => body,
        };
        if let (Some(q), Some(0)) = (&self.query, self.shown.as_ref().map(Vec::len)) {
            self.page.set(usize::from(body.height).max(1));
            let line = super::form::no_match("line", q.text(), "", &[], t);
            super::form::draw(frame, body, vec![line]);
            return;
        }
        let height = usize::from(body.height);
        // A page that grew leaves no empty space below the last row.
        let last = self.rows().saturating_sub(height.max(1));
        let first = match self.ends_at {
            Some(row) => self.top_ending_at(row, height.max(1)),
            None => self.top.min(last),
        };
        self.page.set(height.max(1));
        let lines: Vec<Line> = (first..self.rows())
            .take(height)
            .filter_map(|at| self.row_at(at))
            .map(|i| self.row_line(i, usize::from(body.width), ctx))
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }
}
